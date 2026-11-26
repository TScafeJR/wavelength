//! The V8 side: one isolate per thread, one context per page, modules and the
//! conversion of values. This is the only file that knows about V8.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, Once};
use std::time::{Duration, Instant};

use ::v8;

use super::host::{Arguments, Host, OPERATIONS, Value};
use crate::net::Reply;
use crate::policy::Mode;
use crate::url;

/// How long one script may run without giving control back.
#[cfg(not(test))]
const SCRIPT_LIMIT: Duration = Duration::from_secs(10);
#[cfg(test)]
const SCRIPT_LIMIT: Duration = Duration::from_secs(1);
const HEAP_LIMIT: usize = 1 << 30;

/// Stops a script that runs past its deadline.
struct Watchdog {
    deadline: Mutex<Option<Instant>>,
    changed: Condvar,
}

/// A page's context, and what its scripts act on.
type Window = (v8::Global<v8::Context>, std::rc::Weak<Host>);

struct Shared {
    isolate: RefCell<v8::OwnedIsolate>,
    watchdog: Arc<Watchdog>,
}

thread_local! {
    /// The context of every page on this thread, with its host, by the page's number.
    static WINDOWS: RefCell<HashMap<u64, Window>> = RefCell::default();
    // Leaked on purpose: an isolate must not be dropped while the thread is being torn down.
    static SHARED: &'static Shared = Box::leak(Box::new(start()));
}

fn start() -> Shared {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
    let mut isolate = v8::Isolate::new(v8::CreateParams::default().heap_limits(0, HEAP_LIMIT));
    isolate.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
    isolate.set_promise_reject_callback(promise_rejected);
    isolate.set_host_import_module_dynamically_callback(import_dynamically);
    isolate.set_host_initialize_import_meta_object_callback(import_meta);
    let watchdog = Arc::new(Watchdog {
        deadline: Mutex::new(None),
        changed: Condvar::new(),
    });
    let (watched, handle) = (Arc::clone(&watchdog), isolate.thread_safe_handle());
    std::thread::spawn(move || {
        let Ok(mut deadline) = watched.deadline.lock() else {
            return;
        };
        loop {
            let wait = match *deadline {
                Some(at) => match at.checked_duration_since(Instant::now()) {
                    Some(left) if !left.is_zero() => left,
                    _ => {
                        handle.terminate_execution();
                        *deadline = None;
                        continue;
                    }
                },
                None => Duration::from_secs(3600),
            };
            match watched.changed.wait_timeout(deadline, wait) {
                Ok((guard, _)) => deadline = guard,
                Err(_) => return,
            }
        }
    });
    Shared {
        isolate: RefCell::new(isolate),
        watchdog,
    }
}

struct PendingImport {
    url: Option<String>,
    resolver: v8::Global<v8::PromiseResolver>,
}

/// A module address, its evaluation and who is waiting for it.
type Evaluating = (
    String,
    v8::Global<v8::Promise>,
    v8::Global<v8::PromiseResolver>,
);

/// What a context remembers about its page.
struct State {
    host: Rc<Host>,
    modules: RefCell<HashMap<String, v8::Global<v8::Module>>>,
    imports: RefCell<Vec<PendingImport>>,
    /// Modules whose top-level `await` has not finished, with who is waiting.
    evaluating: RefCell<Vec<Evaluating>>,
    rejections: RefCell<Vec<(v8::Global<v8::Promise>, v8::Global<v8::Value>)>>,
}

/// One page's scripts.
pub struct Engine {
    context: v8::Global<v8::Context>,
    hooks: RefCell<Option<v8::Global<v8::Object>>>,
    state: Rc<State>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let number = self.state.host.number();
        let _ = WINDOWS.try_with(|windows| windows.borrow_mut().remove(&number));
    }
}

type Scope<'a, 's, 'i> = &'a mut v8::PinScope<'s, 'i>;

impl Engine {
    /// Creates a context whose native operations act on `host`.
    pub fn new(host: Rc<Host>) -> Self {
        let state = Rc::new(State {
            host,
            modules: RefCell::default(),
            imports: RefCell::default(),
            evaluating: RefCell::default(),
            rejections: RefCell::default(),
        });
        let shared = SHARED.with(|shared| *shared);
        let mut isolate = shared.isolate.borrow_mut();
        v8::scope!(let scope, &mut *isolate);
        let context = v8::Context::new(scope, v8::ContextOptions::default());
        // Pages of one origin may reach into each other, and others are kept apart.
        if let Some(realm) = state.host.realm() {
            let token =
                v8::String::new_from_utf8(scope, realm.as_bytes(), v8::NewStringType::Internalized);
            if let Some(token) = token {
                context.set_security_token(token.into());
            }
        }
        context.set_slot(Rc::clone(&state));
        let global = v8::Global::new(scope, context);
        WINDOWS.with(|windows| {
            let weak = Rc::downgrade(&state.host);
            windows
                .borrow_mut()
                .insert(state.host.number(), (global, weak))
        });
        Self {
            context: v8::Global::new(scope, context),
            hooks: RefCell::new(None),
            state,
        }
    }

    /// Enters the context, under the watchdog, and runs microtasks on the way out.
    fn enter<T>(&self, work: impl FnOnce(Scope<'_, '_, '_>) -> T) -> T {
        let shared = SHARED.with(|shared| *shared);
        let guard = |deadline: Option<Instant>| {
            if let Ok(mut current) = shared.watchdog.deadline.lock() {
                *current = deadline;
            }
            shared.watchdog.changed.notify_one();
        };
        let mut isolate = shared.isolate.borrow_mut();
        guard(Some(Instant::now() + SCRIPT_LIMIT));
        let result = {
            v8::scope!(let scope, &mut *isolate);
            let context = v8::Local::new(scope, &self.context);
            let scope = &mut v8::ContextScope::new(scope, context);
            let result = work(scope);
            scope.perform_microtask_checkpoint();
            result
        };
        guard(None);
        isolate.cancel_terminate_execution();
        result
    }

    /// Runs the platform script, which returns the hooks the event loop calls.
    pub fn install(&self, source: &str) -> Result<(), String> {
        self.enter(|scope| {
            let native = v8::Object::new(scope);
            for (index, (name, _)) in OPERATIONS.iter().enumerate() {
                let data = v8::Integer::new(scope, index as i32);
                let function = v8::Function::builder(call_native)
                    .data(data.into())
                    .build(scope);
                if let (Some(key), Some(function)) = (v8::String::new(scope, name), function) {
                    native.set(scope, key.into(), function.into());
                }
            }
            let window = v8::Function::new(scope, window_of);
            if let (Some(key), Some(function)) = (v8::String::new(scope, "windowOf"), window) {
                native.set(scope, key.into(), function.into());
            }
            let evaluate = v8::Function::new(scope, evaluate_script);
            if let (Some(key), Some(function)) = (v8::String::new(scope, "evaluate"), evaluate) {
                native.set(scope, key.into(), function.into());
            }
            v8::tc_scope!(let scope, scope);
            let installer = run_source(scope, "wavelength:web", source)
                .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok());
            let receiver = v8::undefined(scope).into();
            let hooks = installer
                .and_then(|function| function.call(scope, receiver, &[native.into()]))
                .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok());
            match hooks {
                Some(hooks) => {
                    *self.hooks.borrow_mut() = Some(v8::Global::new(scope, hooks));
                    Ok(())
                }
                None => Err(caught(scope)),
            }
        })
    }

    /// Calls one of the platform script's hooks.
    pub fn hook(&self, name: &str, arguments: &[Value]) -> Option<Value> {
        let hooks = self.hooks.borrow().clone()?;
        self.enter(|scope| {
            let hooks = v8::Local::new(scope, hooks);
            let key = v8::String::new(scope, name)?;
            let function = hooks.get(scope, key.into())?;
            let function = v8::Local::<v8::Function>::try_from(function).ok()?;
            let arguments: Vec<v8::Local<v8::Value>> = arguments
                .iter()
                .map(|value| to_script(scope, value))
                .collect();
            v8::tc_scope!(let scope, scope);
            match function.call(scope, hooks.into(), &arguments) {
                Some(result) => Some(from_script(scope, result)),
                None => {
                    let message = caught(scope);
                    self.state.host.log(format!("error: {message}"));
                    None
                }
            }
        })
    }

    /// Runs a classic script.
    pub fn run(&self, name: &str, source: &str) -> Result<(), String> {
        self.enter(|scope| {
            v8::tc_scope!(let scope, scope);
            match run_source(scope, name, source) {
                Some(_) => Ok(()),
                None => Err(caught(scope)),
            }
        })
    }

    /// Runs a module. Inline modules pass their source, others are loaded from `url`.
    pub fn run_module(&self, url: &str, source: Option<&str>) -> Result<(), String> {
        self.load_graph(url, source)?;
        self.enter(|scope| {
            v8::tc_scope!(let scope, scope);
            let module = self.state.modules.borrow().get(url).cloned();
            let module = module.ok_or("not loaded")?;
            let module = v8::Local::new(scope, module);
            if module.instantiate_module(scope, resolve_module).is_none() {
                return Err(caught(scope));
            }
            match module.evaluate(scope) {
                Some(_) if module.get_status() == v8::ModuleStatus::Errored => {
                    let error = module.get_exception();
                    // The rejection is reported here, so it is not an unhandled one.
                    self.state.rejections.borrow_mut().clear();
                    Err(describe(scope, error))
                }
                Some(_) => Ok(()),
                None => Err(caught(scope)),
            }
        })
    }

    /// Loads a module and everything it imports, a level at a time.
    fn load_graph(&self, root: &str, source: Option<&str>) -> Result<(), String> {
        let mut wanted = vec![root.to_owned()];
        let mut given = source.map(str::to_owned);
        while !wanted.is_empty() {
            let mut missing: Vec<String> = Vec::new();
            for target in wanted.drain(..) {
                let known = self.state.modules.borrow().contains_key(&target);
                if !known && !missing.contains(&target) {
                    missing.push(target);
                }
            }
            let sources: Vec<(String, Result<String, String>)> = match given.take() {
                Some(source) => vec![(root.to_owned(), Ok(source))],
                None => {
                    let local = self.state.host.url().starts_with("file://");
                    let mode = if local { Mode::Resource } else { Mode::Cors };
                    let replies = self.state.host.load_all(&missing, mode);
                    missing
                        .into_iter()
                        .zip(replies.into_iter().map(script_text))
                        .collect()
                }
            };
            for (target, source) in sources {
                wanted.extend(self.compile_module(&target, &source?)?);
            }
        }
        Ok(())
    }

    /// Compiles a module and returns the addresses it imports.
    fn compile_module(&self, name: &str, source: &str) -> Result<Vec<String>, String> {
        self.enter(|scope| {
            v8::tc_scope!(let scope, scope);
            let compiled = (|| {
                let code = v8::String::new(scope, source)?;
                let resource = v8::String::new(scope, name)?.into();
                let origin = v8::ScriptOrigin::new(
                    scope, resource, 0, 0, false, 0, None, false, false, true, None,
                );
                let mut source = v8::script_compiler::Source::new(code, Some(&origin));
                v8::script_compiler::compile_module(scope, &mut source)
            })();
            let Some(module) = compiled else {
                return Err(caught(scope));
            };
            let requests = module.get_module_requests();
            let mut imports = Vec::new();
            for index in 0..requests.length() {
                let request = requests
                    .get(scope, index)
                    .and_then(|data| v8::Local::<v8::ModuleRequest>::try_from(data).ok());
                let Some(request) = request else {
                    continue;
                };
                let specifier = request.get_specifier().to_rust_string_lossy(scope);
                imports.push(resolve_specifier(name, &specifier)?);
            }
            let module = v8::Global::new(scope, module);
            self.state
                .modules
                .borrow_mut()
                .insert(name.to_owned(), module);
            Ok(imports)
        })
    }

    /// Carries out the `import()` calls made since last time. Returns whether there were any.
    pub fn run_imports(&self) -> bool {
        let pending = std::mem::take(&mut *self.state.imports.borrow_mut());
        let worked = !pending.is_empty();
        for import in pending {
            let loaded = match &import.url {
                Some(target) => self.load_graph(target, None).map(|()| target.clone()),
                None => Err("cannot resolve the module specifier".to_owned()),
            };
            self.enter(|scope| {
                let resolver = v8::Local::new(scope, &import.resolver);
                let outcome = loaded.and_then(|target| {
                    v8::tc_scope!(let scope, scope);
                    let module = self.state.modules.borrow().get(&target).cloned();
                    let module = v8::Local::new(scope, module.ok_or("not loaded")?);
                    if module.instantiate_module(scope, resolve_module).is_none() {
                        return Err(caught(scope));
                    }
                    let promise = module
                        .evaluate(scope)
                        .and_then(|value| v8::Local::<v8::Promise>::try_from(value).ok())
                        .ok_or_else(|| caught(scope))?;
                    promise.mark_as_handled();
                    Ok((target, v8::Global::new(scope, promise)))
                });
                match outcome {
                    Ok((target, promise)) => self.state.evaluating.borrow_mut().push((
                        target,
                        promise,
                        import.resolver.clone(),
                    )),
                    Err(message) => reject(scope, resolver, &message),
                }
            });
        }
        self.settle_imports() || worked
    }

    /// Answers `import()` calls whose modules have finished evaluating.
    fn settle_imports(&self) -> bool {
        let waiting = std::mem::take(&mut *self.state.evaluating.borrow_mut());
        if waiting.is_empty() {
            return false;
        }
        let mut settled = false;
        self.enter(|scope| {
            for (target, promise, resolver) in waiting {
                let local = v8::Local::new(scope, &promise);
                let answer = v8::Local::new(scope, &resolver);
                match local.state() {
                    v8::PromiseState::Pending => self
                        .state
                        .evaluating
                        .borrow_mut()
                        .push((target, promise, resolver)),
                    v8::PromiseState::Rejected => {
                        let reason = local.result(scope);
                        answer.reject(scope, reason);
                        settled = true;
                    }
                    v8::PromiseState::Fulfilled => {
                        let module = self.state.modules.borrow().get(&target).cloned();
                        if let Some(module) = module {
                            let module = v8::Local::new(scope, module);
                            let namespace = module.get_module_namespace();
                            answer.resolve(scope, namespace);
                        }
                        settled = true;
                    }
                }
            }
        });
        settled
    }

    /// Whether an `import()` is waiting for anything.
    pub fn importing(&self) -> bool {
        !self.state.imports.borrow().is_empty() || !self.state.evaluating.borrow().is_empty()
    }

    /// Reports promises that were rejected and never handled.
    pub fn report_rejections(&self) {
        let rejected = std::mem::take(&mut *self.state.rejections.borrow_mut());
        if rejected.is_empty() {
            return;
        }
        let Some(hooks) = self.hooks.borrow().clone() else {
            return;
        };
        self.enter(|scope| {
            let hooks = v8::Local::new(scope, hooks);
            for (_, reason) in rejected {
                let reason = v8::Local::new(scope, reason);
                let message = describe(scope, reason);
                let handler = v8::String::new(scope, "rejected")
                    .and_then(|key| hooks.get(scope, key.into()))
                    .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok());
                let quiet = handler
                    .and_then(|handler| handler.call(scope, hooks.into(), &[reason]))
                    .is_some_and(|result| result.is_true());
                if !quiet {
                    self.state
                        .host
                        .log(format!("unhandled rejection: {message}"));
                }
            }
        });
    }
}

fn script_text(reply: Result<Reply, String>) -> Result<String, String> {
    let reply = reply?;
    if !(200..300).contains(&reply.status) {
        return Err(format!("{}: status {}", reply.url, reply.status));
    }
    // A missing chunk is often answered with the site's HTML page.
    let kind = reply.header("content-type").unwrap_or_default();
    if kind.starts_with("text/html") && !reply.url.starts_with("file://") {
        return Err(format!("{}: not a script", reply.url));
    }
    Ok(String::from_utf8_lossy(&reply.body).into_owned())
}

fn resolve_specifier(base: &str, specifier: &str) -> Result<String, String> {
    let relative = ["./", "../", "/"].iter().any(|p| specifier.starts_with(p));
    if !relative && !specifier.contains("://") {
        return Err(format!("cannot resolve module \"{specifier}\""));
    }
    url::resolve(base, specifier).ok_or_else(|| format!("cannot resolve module \"{specifier}\""))
}

fn run_source<'s>(
    scope: &v8::PinScope<'s, '_>,
    name: &str,
    source: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let code = v8::String::new(scope, source)?;
    let resource = v8::String::new(scope, name)?.into();
    let origin = v8::ScriptOrigin::new(
        scope, resource, 0, 0, false, 0, None, false, false, false, None,
    );
    v8::Script::compile(scope, code, Some(&origin))?.run(scope)
}

/// An error with its stack, as text.
fn describe(scope: &v8::PinScope<'_, '_>, error: v8::Local<v8::Value>) -> String {
    let stack = v8::Local::<v8::Object>::try_from(error)
        .ok()
        .zip(v8::String::new(scope, "stack"))
        .and_then(|(object, key)| object.get(scope, key.into()))
        .filter(|stack| stack.is_string());
    stack.unwrap_or(error).to_rust_string_lossy(scope)
}

/// The exception a try-catch scope holds, as text.
fn caught<'s, 'o, 'i>(
    scope: &mut v8::PinnedRef<'_, v8::TryCatch<'s, 'o, v8::HandleScope<'i>>>,
) -> String {
    if scope.has_terminated() {
        return "the script ran for too long".to_owned();
    }
    match scope.exception() {
        Some(error) => describe(scope, error),
        None => "unknown error".to_owned(),
    }
}

fn reject(scope: &v8::PinScope<'_, '_>, resolver: v8::Local<v8::PromiseResolver>, message: &str) {
    if let Some(message) = v8::String::new(scope, message) {
        let error = v8::Exception::type_error(scope, message);
        resolver.reject(scope, error);
    }
}

fn to_script<'s>(scope: &v8::PinScope<'s, '_>, value: &Value) -> v8::Local<'s, v8::Value> {
    match value {
        Value::Null => v8::null(scope).into(),
        Value::Bool(flag) => v8::Boolean::new(scope, *flag).into(),
        Value::Number(number) => v8::Number::new(scope, *number).into(),
        Value::Text(text) => match v8::String::new(scope, text) {
            Some(text) => text.into(),
            None => v8::null(scope).into(),
        },
        Value::Bytes(bytes) => {
            let length = bytes.len();
            let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes.clone()).make_shared();
            let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
            match v8::Uint8Array::new(scope, buffer, 0, length) {
                Some(array) => array.into(),
                None => v8::null(scope).into(),
            }
        }
        Value::Numbers(list) => {
            let items: Vec<v8::Local<v8::Value>> = list
                .iter()
                .map(|number| v8::Number::new(scope, *number).into())
                .collect();
            v8::Array::new_with_elements(scope, &items).into()
        }
        Value::Texts(list) => {
            let items: Vec<v8::Local<v8::Value>> = list
                .iter()
                .map(|text| to_script(scope, &Value::Text(text.clone())))
                .collect();
            v8::Array::new_with_elements(scope, &items).into()
        }
    }
}

fn from_script(scope: &v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> Value {
    if value.is_null_or_undefined() {
        Value::Null
    } else if value.is_boolean() {
        Value::Bool(value.is_true())
    } else if value.is_number() {
        Value::Number(value.number_value(scope).unwrap_or(0.0))
    } else if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let mut bytes = vec![0; view.byte_length()];
        view.copy_contents(&mut bytes);
        Value::Bytes(bytes)
    } else if let Ok(array) = v8::Local::<v8::Array>::try_from(value) {
        Value::Texts(
            (0..array.length())
                .filter_map(|index| array.get_index(scope, index))
                .map(|item| item.to_rust_string_lossy(scope))
                .collect(),
        )
    } else if value.is_string() {
        Value::Text(value.to_rust_string_lossy(scope))
    } else {
        Value::Null
    }
}

fn state(scope: &v8::PinScope<'_, '_>) -> Option<Rc<State>> {
    scope.get_current_context().get_slot::<State>()
}

fn call_native(
    scope: &mut v8::PinScope<'_, '_>,
    arguments: v8::FunctionCallbackArguments,
    mut result: v8::ReturnValue,
) {
    let index = arguments.data().uint32_value(scope).unwrap_or(0) as usize;
    let (Some(state), Some((_, operation))) = (state(scope), OPERATIONS.get(index)) else {
        return;
    };
    let values = (0..arguments.length())
        .map(|index| from_script(scope, arguments.get(index)))
        .collect();
    match operation(&state.host, &Arguments(values)) {
        Some(value) => result.set(to_script(scope, &value)),
        None => result.set_null(),
    }
}

/// The window of a related page of the same origin: `windowOf(relation)`.
fn window_of(
    scope: &mut v8::PinScope<'_, '_>,
    arguments: v8::FunctionCallbackArguments,
    mut result: v8::ReturnValue,
) {
    let Some(state) = state(scope) else {
        return;
    };
    let relation = arguments.get(0).integer_value(scope).unwrap_or(i64::MIN);
    let Some(page) = state.host.relative(relation) else {
        return;
    };
    let found = WINDOWS.with(|windows| windows.borrow().get(&page).cloned());
    let Some((context, host)) = found else {
        return;
    };
    let akin = host
        .upgrade()
        .is_some_and(|other| state.host.is_akin(&other));
    if akin {
        let context = v8::Local::new(scope, context);
        result.set(context.global(scope).into());
    }
}

/// Runs a classic script from within another: `evaluate(source, name)`.
fn evaluate_script(
    scope: &mut v8::PinScope<'_, '_>,
    arguments: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let source = arguments.get(0).to_rust_string_lossy(scope);
    let name = arguments.get(1).to_rust_string_lossy(scope);
    // An exception simply propagates to the caller.
    let _ = run_source(scope, &name, &source);
}

fn resolve_module<'s>(
    context: v8::Local<'s, v8::Context>,
    specifier: v8::Local<'s, v8::String>,
    _: v8::Local<'s, v8::FixedArray>,
    referrer: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    v8::callback_scope!(unsafe scope, context);
    let state = context.get_slot::<State>()?;
    let specifier = specifier.to_rust_string_lossy(scope);
    let modules = state.modules.borrow();
    let base = modules
        .iter()
        .find(|(_, module)| **module == referrer)
        .map(|(url, _)| url)?;
    let module = modules.get(&resolve_specifier(base, &specifier).ok()?)?;
    Some(v8::Local::new(scope, module))
}

fn import_dynamically<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    _: v8::Local<'s, v8::Data>,
    referrer: v8::Local<'s, v8::Value>,
    specifier: v8::Local<'s, v8::String>,
    _: v8::Local<'s, v8::FixedArray>,
) -> Option<v8::Local<'s, v8::Promise>> {
    let resolver = v8::PromiseResolver::new(scope)?;
    let state = state(scope)?;
    let specifier = specifier.to_rust_string_lossy(scope);
    let mut base = referrer.to_rust_string_lossy(scope);
    if !base.contains("://") {
        base = state.host.url();
    }
    state.imports.borrow_mut().push(PendingImport {
        url: resolve_specifier(&base, &specifier).ok(),
        resolver: v8::Global::new(scope, resolver),
    });
    Some(resolver.get_promise(scope))
}

extern "C" fn import_meta(
    context: v8::Local<v8::Context>,
    module: v8::Local<v8::Module>,
    meta: v8::Local<v8::Object>,
) {
    v8::callback_scope!(unsafe scope, context);
    let Some(state) = context.get_slot::<State>() else {
        return;
    };
    let modules = state.modules.borrow();
    let name = modules.iter().find(|(_, known)| **known == module);
    if let Some((name, _)) = name
        && let (Some(key), Some(value)) =
            (v8::String::new(scope, "url"), v8::String::new(scope, name))
    {
        meta.create_data_property(scope, key.into(), value.into());
    }
}

extern "C" fn promise_rejected(message: v8::PromiseRejectMessage) {
    v8::callback_scope!(unsafe scope, &message);
    let Some(state) = state(scope) else {
        return;
    };
    let promise = message.get_promise();
    match message.get_event() {
        v8::PromiseRejectEvent::PromiseRejectWithNoHandler => {
            if let Some(reason) = message.get_value() {
                let entry = (
                    v8::Global::new(scope, promise),
                    v8::Global::new(scope, reason),
                );
                state.rejections.borrow_mut().push(entry);
            }
        }
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => {
            state
                .rejections
                .borrow_mut()
                .retain(|(known, _)| *known != promise);
        }
        _ => {}
    }
}
