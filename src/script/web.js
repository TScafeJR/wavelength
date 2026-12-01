// The web platform, built on the native operations in host.rs.
// Evaluates to a function that installs it and returns the hooks the event loop calls.
(function (native) {
  'use strict';
  const global = globalThis;
  // What the engine itself gives every global scope, before anything here adds to it.
  const BUILT_IN = new Set(Reflect.ownKeys(global));
  // Whether this is a worker's global scope rather than a window's.
  const WORKER = native.isWorker();
  const ID = Symbol('id');
  const define = (target, name, value) =>
    Object.defineProperty(target, name, { value, writable: true, configurable: true, enumerable: false });
  const expose = (values) => { for (const name of Object.keys(values)) define(global, name, values[name]); };
  // SVG's names with capitals, as HTML parsers give them back.
  const SVG_CASE = Object.fromEntries('altGlyph altGlyphDef altGlyphItem animateColor animateMotion animateTransform clipPath feBlend feColorMatrix feComponentTransfer feComposite feConvolveMatrix feDiffuseLighting feDisplacementMap feDistantLight feDropShadow feFlood feFuncA feFuncB feFuncG feFuncR feGaussianBlur feImage feMerge feMergeNode feMorphology feOffset fePointLight feSpecularLighting feSpotLight feTile feTurbulence foreignObject glyphRef linearGradient radialGradient textPath'.split(' ').map((name) => [name.toLowerCase(), name]));
  const HTML_NS = 'http://www.w3.org/1999/xhtml';
  const SVG_NS = 'http://www.w3.org/2000/svg';

  class DOMException extends Error {
    constructor(message = '', name = 'Error') { super(message); define(this, 'name', name); }
    get code() { return { NotFoundError: 8, HierarchyRequestError: 3, SyntaxError: 12, AbortError: 20, InvalidCharacterError: 5 }[this.name] || 0; }
  }

  const report = (error) => {
    const text = error && error.stack ? error.stack : String(error);
    const event = new ErrorEvent('error', { message: String(error && error.message || error), error, cancelable: true });
    let quiet = false;
    try { quiet = !windowTarget.dispatchEvent(event); } catch (_) { /* a broken error handler changes nothing */ }
    if (!quiet) native.log('error: ' + text);
    // What a worker does not handle reaches the page that started it.
    if (!quiet && WORKER) native.workerError('Uncaught ' + (error && error.name && error.message !== undefined ? `${error.name}: ${error.message}` : String(error)));
  };

  // ---- Events ----
  // Events the browser makes of what someone did are trusted, as every browser's are; those a
  // page makes, even while someone does something, are not.
  let trusting = false;
  const untrusted = (work) => { const was = trusting; trusting = false; try { return work(); } finally { trusting = was; } };
  class Event {
    constructor(type, init = {}) {
      this.type = String(type);
      this.bubbles = !!init.bubbles; this.cancelable = !!init.cancelable; this.composed = !!init.composed;
      this.target = null; this.currentTarget = null; this.eventPhase = 0; this.defaultPrevented = false;
      this.timeStamp = native.now(); define(this, 'isTrusted', trusting);
      define(this, '_stop', false); define(this, '_stopNow', false); define(this, '_path', []);
    }
    preventDefault() { if (this.cancelable && !this._passive) this.defaultPrevented = true; }
    stopPropagation() { this._stop = true; }
    stopImmediatePropagation() { this._stop = this._stopNow = true; }
    composedPath() {
      if (!this.currentTarget || !shadowsUsed) return this.currentTarget ? this._path.slice() : [];
      // What is inside closed trees stays there.
      return this._path.filter((n) => { for (let root = n instanceof Node ? n.getRootNode() : null; root instanceof ShadowRoot; root = root.host.getRootNode()) { let inside = false; for (let c = this.currentTarget; c instanceof Node; c = c.parentNode || (c instanceof ShadowRoot ? c.host : null)) inside = inside || c === root; if (root.mode === 'closed' && !inside) return false; } return true; });
    }
    get returnValue() { return !this.defaultPrevented; }
    set returnValue(value) { if (!value) this.preventDefault(); }
    get cancelBubble() { return this._stop; }
    set cancelBubble(value) { if (value) this._stop = true; }
    get srcElement() { return this.target; }
    initEvent(type, bubbles, cancelable) { this.type = type; this.bubbles = !!bubbles; this.cancelable = !!cancelable; }
  }
  Object.assign(Event, { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 });
  const eventClass = (Base, fields) => class extends Base {
    constructor(type, init = {}) {
      super(type, init);
      for (const name of Object.keys(fields)) this[name] = init[name] !== undefined ? init[name] : fields[name];
    }
  };
  const CustomEvent = eventClass(Event, { detail: null });
  CustomEvent.prototype.initCustomEvent = function (type, bubbles, cancelable, detail) { this.initEvent(type, bubbles, cancelable); this.detail = detail; };
  const UIEvent = eventClass(Event, { view: null, detail: 0 });
  const modifiers = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
  const MouseEvent = eventClass(UIEvent, { screenX: 0, screenY: 0, clientX: 0, clientY: 0, pageX: 0, pageY: 0, offsetX: 0, offsetY: 0, movementX: 0, movementY: 0, button: 0, buttons: 0, relatedTarget: null, ...modifiers });
  MouseEvent.prototype.getModifierState = KeyboardModifier;
  function KeyboardModifier(name) { return !!this[{ Control: 'ctrlKey', Shift: 'shiftKey', Alt: 'altKey', Meta: 'metaKey' }[name]]; }
  Object.defineProperties(MouseEvent.prototype, { x: { get() { return this.clientX; } }, y: { get() { return this.clientY; } } });
  const PointerEvent = eventClass(MouseEvent, { pointerId: 1, width: 1, height: 1, pressure: 0, pointerType: 'mouse', isPrimary: true });
  const WheelEvent = eventClass(MouseEvent, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
  const DragEvent = eventClass(MouseEvent, { dataTransfer: null });
  const KeyboardEvent = eventClass(UIEvent, { key: '', code: '', location: 0, repeat: false, isComposing: false, keyCode: 0, which: 0, charCode: 0, ...modifiers });
  KeyboardEvent.prototype.getModifierState = KeyboardModifier;
  const FocusEvent = eventClass(UIEvent, { relatedTarget: null });
  const InputEvent = eventClass(UIEvent, { data: null, inputType: '', isComposing: false });
  const CompositionEvent = eventClass(UIEvent, { data: '' });
  const TouchEvent = eventClass(UIEvent, { touches: [], targetTouches: [], changedTouches: [], ...modifiers });
  const ErrorEvent = eventClass(Event, { message: '', filename: '', lineno: 0, colno: 0, error: null });
  const PromiseRejectionEvent = eventClass(Event, { promise: null, reason: undefined });
  const MessageEvent = eventClass(Event, { data: null, origin: '', lastEventId: '', source: null, ports: [] });
  const PopStateEvent = eventClass(Event, { state: null });
  const HashChangeEvent = eventClass(Event, { oldURL: '', newURL: '' });
  const PageTransitionEvent = eventClass(Event, { persisted: false });
  const StorageEvent = eventClass(Event, { key: null, oldValue: null, newValue: null, url: '', storageArea: null });
  const TransitionEvent = eventClass(Event, { propertyName: '', elapsedTime: 0, pseudoElement: '' });
  const AnimationEvent = eventClass(Event, { animationName: '', elapsedTime: 0, pseudoElement: '' });
  const ProgressEvent = eventClass(Event, { lengthComputable: false, loaded: 0, total: 0 });
  const CloseEvent = eventClass(Event, { wasClean: false, code: 0, reason: '' });
  const SubmitEvent = eventClass(Event, { submitter: null });
  const ClipboardEvent = eventClass(Event, { clipboardData: null });
  const BeforeUnloadEvent = eventClass(Event, {});
  const MediaQueryListEvent = eventClass(Event, { media: '', matches: false });

  const listenersOf = new WeakMap();
  class EventTarget {
    addEventListener(type, callback, options) {
      if (!callback) return;
      const o = typeof options === 'object' && options ? options : { capture: !!options };
      if (o.signal && o.signal.aborted) return;
      let map = listenersOf.get(this); if (!map) listenersOf.set(this, map = new Map());
      let list = map.get(type = String(type)); if (!list) map.set(type, list = []);
      if (list.some((l) => l.callback === callback && l.capture === !!o.capture)) return;
      list.push({ callback, capture: !!o.capture, once: !!o.once, passive: !!o.passive, removed: false });
      if (o.signal) o.signal.addEventListener('abort', () => this.removeEventListener(type, callback, o), { once: true });
    }
    removeEventListener(type, callback, options) {
      const capture = typeof options === 'object' && options ? !!options.capture : !!options;
      const map = listenersOf.get(this), list = map && map.get(String(type)); if (!list) return;
      const index = list.findIndex((l) => l.callback === callback && l.capture === capture);
      if (index >= 0) { list[index].removed = true; map.set(String(type), list.filter((_, i) => i !== index)); }
    }
    dispatchEvent(event) {
      if (!(event instanceof Event)) throw new TypeError('not an Event');
      const path = [this];
      for (let next = parentTarget(this, event, this); next; next = parentTarget(next, event, this)) path.push(next);
      event._path = path; event.target = this;
      // Seen from outside a shadow tree, an event comes from the tree's host.
      const seen = shadowsUsed && this instanceof Node ? path.map((at) => retarget(this, at)) : null;
      const fire = (index, phase) => {
        if (event._stop) return;
        const target = path[index];
        if (seen) { event.target = seen[index]; if (phase !== 1 && seen[index] === target) phase = 2; }
        event.currentTarget = target; event.eventPhase = phase;
        invoke(target, event, phase);
      };
      for (let i = path.length - 1; i > 0; i--) fire(i, 1);
      fire(0, 2);
      for (let i = 1; i < path.length; i++) if (event.bubbles || seen && seen[i] === path[i]) fire(i, 3);
      event.currentTarget = null; event.eventPhase = 0;
      if (seen) event.target = seen[path.length - 1];
      return !event.defaultPrevented;
    }
  }
  const retarget = (node, from) => {
    if (!(from instanceof Node)) from = document;
    for (; ;) {
      const root = node.getRootNode();
      if (!(root instanceof ShadowRoot)) return node;
      for (let n = from; n; n = n.parentNode || (n instanceof ShadowRoot ? n.host : null)) if (n === root) return node;
      node = root.host;
    }
  };
  const parentTarget = (target, event, origin) => {
    if (target === windowTarget || target === global) return null;
    if (target === document) return event.type === 'load' ? null : windowTarget;
    if (!(target instanceof Node)) return null;
    if (shadowsUsed) {
      if (target instanceof ShadowRoot) return event.composed || origin.getRootNode() !== target ? target.host : null;
      const slot = native.assignedSlot(target[ID]); if (slot >= 0) return wrap(slot);
    }
    return target.parentNode;
  };
  const invoke = (target, event, phase) => {
    const map = listenersOf.get(target), list = map && map.get(event.type);
    const self = target === windowTarget ? global : target;
    if (target === windowTarget) event.currentTarget = global;
    if (list) for (const entry of list.slice()) {
      if (entry.removed || (phase === 1 && !entry.capture) || (phase === 3 && entry.capture)) continue;
      if (entry.once) target.removeEventListener(event.type, entry.callback, { capture: entry.capture });
      event._passive = entry.passive;
      try {
        untrusted(() => {
          if (typeof entry.callback === 'function') entry.callback.call(self, event);
          else if (typeof entry.callback.handleEvent === 'function') entry.callback.handleEvent(event);
        });
      } catch (error) { if (event.type !== 'error') report(error); else native.log('error: ' + (error && error.stack || error)); }
      event._passive = false;
      if (event._stopNow) return;
    }
    if (phase === 1) return;
    const handler = handlerOf(target, event.type);
    if (handler) try {
      const result = untrusted(() => event.type === 'error' && target === windowTarget
        ? handler.call(self, event.message, event.filename, event.lineno, event.colno, event.error)
        : handler.call(self, event));
      if (result === (event.type === 'error' && target === windowTarget)) event.preventDefault();
    } catch (error) { if (event.type !== 'error') report(error); }
  };
  const handlers = new WeakMap();
  const handlerOf = (target, type) => {
    const set = handlers.get(target);
    if (set && type in set) return typeof set[type] === 'function' ? set[type] : null;
    if (target instanceof Element) {
      const source = target.getAttribute('on' + type);
      if (source) try { return new Function('event', source); } catch (_) { return null; }
    }
    return null;
  };
  const HANDLED = 'abort blur change click close contextmenu copy cut dblclick drag dragend dragenter dragleave dragover dragstart drop error focus focusin focusout input invalid keydown keypress keyup load loadend loadstart mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress reset resize scroll scrollend select submit toggle transitionend animationend animationstart wheel'.split(' ');
  const addHandlers = (proto, names, owner = (self) => self) => {
    for (const type of names) Object.defineProperty(proto, 'on' + type, {
      configurable: true, enumerable: true,
      get() { const set = handlers.get(owner(this)); return set && set[type] || null; },
      set(value) { let set = handlers.get(owner(this)); if (!set) handlers.set(owner(this), set = {}); set[type] = value; },
    });
  };
  const windowTarget = new EventTarget();

  // ---- Nodes ----
  const wrappers = new Map();
  let shadowsUsed = false;
  const observers = new Set();
  const wrap = (id) => {
    if (id === null || id === undefined || id < 0) return null;
    let node = wrappers.get(id);
    if (!node) {
      const type = native.type(id);
      if (type === null) return null;
      const proto = type === 1 ? elementClass(id).prototype
        : { 3: Text, 8: Comment, 9: Document, 11: shadowsUsed && native.host(id) >= 0 ? ShadowRoot : DocumentFragment }[type].prototype;
      node = Object.create(proto);
      define(node, ID, id);
      wrappers.set(id, node);
    }
    return node;
  };
  const scriptsIn = (node) => {
    const list = listOf(native.query(node[ID], 'script', true));
    if (node.localName === 'script') list.unshift(node);
    return list;
  };
  class NodeList extends Array {
    static get [Symbol.species]() { return Array; }
    item(index) { return this[index] || null; }
    namedItem(name) { return this.find((n) => n.id === name || n.getAttribute && n.getAttribute('name') === name) || null; }
  }
  class HTMLCollection extends NodeList {}
  const listOf = (ids, Type = NodeList) => { const list = new Type(); for (const id of ids || []) list.push(wrap(id)); return list; };
  const record = (type, target, extra) => {
    if (!observers.size) return;
    for (const observer of observers) observer._note(type, target, extra);
  };
  // Custom elements are told about what happens to them after each change.
  const definitions = new Map(), constructors = new Map(), upgraded = new WeakMap();
  const react = (element, name, ...args) => {
    const definition = upgraded.get(element), callback = definition && definition.callbacks[name];
    if (callback) try { callback.apply(element, args); } catch (e) { report(e); }
  };
  const inserted = (nodes) => {
    for (const node of nodes) {
      if (!node.isConnected) continue;
      for (const id of native.active(node[ID]) || []) {
        const element = wrap(id); if (!element || !element.isConnected) continue;
        if (element.localName.includes('-')) { if (upgraded.has(element)) react(element, 'connectedCallback'); else upgrade(element); }
        else activate(element);
      }
    }
    slotsMayChange(nodes);
  };
  const customsIn = (node) => definitions.size && node.isConnected && node.nodeType === 1 ? listOf(native.active(node[ID])).filter((e) => upgraded.has(e)) : [];
  const customsUnder = (node) => definitions.size && node.isConnected ? listOf(native.active(node[ID])).filter((e) => e !== node && upgraded.has(e)) : [];
  const removed = (elements) => { for (const element of elements) if (!element.isConnected) react(element, 'disconnectedCallback'); };
  const upgrade = (element) => {
    const definition = definitions.get(element.localName);
    if (!definition || upgraded.has(element)) return;
    upgraded.set(element, definition); definition.stack.push(element);
    try { if (new definition.constructor() !== element) throw new TypeError('the constructor returned another element'); }
    catch (e) { upgraded.delete(element); report(e); return; } finally { definition.stack.pop(); }
    native.setDefined(element[ID]);
    for (const name of definition.observed) { const value = native.attribute(element[ID], name); if (value !== null) react(element, 'attributeChangedCallback', name, null, value, null); }
    if (element.isConnected) react(element, 'connectedCallback');
  };
  // Slots hear when what they show changes.
  let slotCheckDue = false; const slotContents = new WeakMap();
  const slotsMayChange = (nodes) => {
    if (!shadowsUsed || slotCheckDue) return; slotCheckDue = true;
    queueMicrotask(() => {
      slotCheckDue = false;
      for (const root of liveRoots()) for (const slot of root.querySelectorAll('slot')) {
        const now = (native.assignedNodes(slot[ID]) || []).join(), before = slotContents.get(slot) || '';
        if (now !== before) { slotContents.set(slot, now); slot.dispatchEvent(new Event('slotchange', { bubbles: true })); }
      }
    });
  };
  const rootRefs = new Set();
  const liveRoots = () => { const out = []; for (const id of rootRefs) { const root = wrap(id); if (root && root.isConnected) out.push(root); } return out; };

  class Node extends EventTarget {
    get nodeType() { return native.type(this[ID]); }
    get nodeName() { return { 3: '#text', 8: '#comment', 9: '#document', 11: '#document-fragment' }[this.nodeType]; }
    get nodeValue() { return null; } set nodeValue(_) { }
    get parentNode() { return wrap(native.parent(this[ID])); }
    get parentElement() { const p = this.parentNode; return p && p.nodeType === 1 ? p : null; }
    get childNodes() { return listOf(native.children(this[ID])); }
    get firstChild() { return wrap(native.first(this[ID])); }
    get lastChild() { return wrap(native.last(this[ID])); }
    get nextSibling() { return wrap(native.next(this[ID])); }
    get previousSibling() { return wrap(native.previous(this[ID])); }
    get isConnected() { return native.connected(this[ID]); }
    get ownerDocument() { return this === document ? null : document; }
    get baseURI() { return document.baseURI; }
    get textContent() { return this === document ? null : native.text(this[ID]); }
    set textContent(value) {
      const text = value === null || value === undefined ? '' : String(value);
      const removedNodes = observers.size ? this.childNodes : [], leaving = customsUnder(this);
      native.setText(this[ID], text);
      removed(leaving); slotsMayChange();
      record('childList', this, { addedNodes: observers.size ? this.childNodes : [], removedNodes });
    }
    hasChildNodes() { return native.first(this[ID]) >= 0; }
    contains(other) { return !!other && other[ID] !== undefined && native.contains(this[ID], other[ID]); }
    getRootNode(options) { let node = this; for (; ;) { for (let p = node.parentNode; p; p = node.parentNode) node = p; if (!(options && options.composed) || !(node instanceof ShadowRoot)) return node; node = node.host; } }
    get assignedSlot() { const slot = shadowsUsed ? wrap(native.assignedSlot(this[ID])) : null; return slot && slot.getRootNode().mode === 'open' ? slot : null; }
    isSameNode(other) { return this === other; }
    isEqualNode(other) { return !!other && (this === other || this.nodeType === other.nodeType && this.nodeType === 1 && this.outerHTML === other.outerHTML); }
    appendChild(child) { return this.insertBefore(child, null); }
    insertBefore(child, reference) {
      if (!(child instanceof Node)) throw new TypeError('parameter 1 is not of type Node');
      const added = child.nodeType === 11 ? child.childNodes : [child];
      const from = observers.size && child.nodeType !== 11 ? child.parentNode : null;
      const leaving = definitions.size && child.nodeType === 1 ? customsIn(child) : [];
      const problem = native.insert(this[ID], child[ID], reference ? reference[ID] : -1);
      if (problem) throw new DOMException(problem, problem.includes('reference') ? 'NotFoundError' : 'HierarchyRequestError');
      if (from) record('childList', from, { addedNodes: [], removedNodes: [child] });
      record('childList', this, { addedNodes: added, removedNodes: [] });
      for (const element of leaving) react(element, 'disconnectedCallback');
      inserted(added);
      return child;
    }
    removeChild(child) {
      if (!child || native.parent(child[ID]) !== this[ID]) throw new DOMException('The node to be removed is not a child of this node.', 'NotFoundError');
      const leaving = customsIn(child);
      native.remove(child[ID]);
      removed(leaving); slotsMayChange();
      record('childList', this, { addedNodes: [], removedNodes: [child] });
      return child;
    }
    replaceChild(next, old) { const after = old.nextSibling; this.removeChild(old); this.insertBefore(next, after === next ? next.nextSibling : after); return old; }
    cloneNode(deep = false) {
      const copy = wrap(native.clone(this[ID], !!deep));
      if (copy.nodeType === 1 || copy.nodeType === 11) { const from = scriptsIn(this), to = scriptsIn(copy); to.forEach((node, i) => { if (from[i] && prop(from[i]).started) prop(node).started = true; }); if (definitions.size && copy.nodeType === 1) for (const e of listOf(native.active(copy[ID]))) if (e.localName.includes('-')) upgrade(e); }
      return copy;
    }
    normalize() {
      let previous = null;
      for (const node of this.childNodes) {
        if (node.nodeType !== 3) { previous = null; node.normalize(); continue; }
        if (!node.data) node.remove();
        else if (previous) { previous.data += node.data; node.remove(); } else previous = node;
      }
    }
    compareDocumentPosition(other) {
      if (this === other) return 0;
      if (native.contains(this[ID], other[ID])) return 20;
      if (native.contains(other[ID], this[ID])) return 10;
      const chain = (n) => { const out = []; for (; n; n = n.parentNode) out.unshift(n); return out; };
      const a = chain(this), b = chain(other);
      if (a[0] !== b[0]) return 37;
      let i = 0; while (a[i] === b[i]) i++;
      const siblings = native.children(a[i - 1][ID]);
      return siblings.indexOf(a[i][ID]) < siblings.indexOf(b[i][ID]) ? 4 : 2;
    }
  }
  const TYPES = { ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16 };
  Object.assign(Node, TYPES); for (const name of Object.keys(TYPES)) define(Node.prototype, name, TYPES[name]);

  const toNode = (value) => value instanceof Node ? value : document.createTextNode(String(value));
  const childMixin = {
    remove() { const p = this.parentNode; if (p) p.removeChild(this); },
    before(...nodes) { const p = this.parentNode; if (p) for (const n of nodes) p.insertBefore(toNode(n), this); },
    after(...nodes) { const p = this.parentNode, next = this.nextSibling; if (p) for (const n of nodes) p.insertBefore(toNode(n), next); },
    replaceWith(...nodes) { const p = this.parentNode; if (!p) return; const next = this.nextSibling; p.removeChild(this); for (const n of nodes) p.insertBefore(toNode(n), next); },
  };
  const siblingMixin = {
    get nextElementSibling() { let n = this.nextSibling; while (n && n.nodeType !== 1) n = n.nextSibling; return n; },
    get previousElementSibling() { let n = this.previousSibling; while (n && n.nodeType !== 1) n = n.previousSibling; return n; },
  };
  const query = (node, selector, all) => {
    const found = native.query(node[ID], String(selector), all);
    if (found === null) throw new DOMException(`'${selector}' is not a valid selector.`, 'SyntaxError');
    return found;
  };
  const parentMixin = {
    get children() { return listOf((native.children(this[ID]) || []).filter((id) => native.type(id) === 1), HTMLCollection); },
    get childElementCount() { return this.children.length; },
    get firstElementChild() { return this.children[0] || null; },
    get lastElementChild() { const c = this.children; return c[c.length - 1] || null; },
    append(...nodes) { for (const n of nodes) this.appendChild(toNode(n)); },
    prepend(...nodes) { const first = this.firstChild; for (const n of nodes) this.insertBefore(toNode(n), first); },
    replaceChildren(...nodes) { for (const c of this.childNodes) this.removeChild(c); this.append(...nodes); },
    querySelector(selector) { const found = query(this, selector, false); return found.length ? wrap(found[0]) : null; },
    querySelectorAll(selector) { return listOf(query(this, selector, true)); },
    getElementsByTagName(name) { return listOf(native.query(this[ID], name === '*' ? '*' : String(name).toLowerCase(), true), HTMLCollection); },
    getElementsByTagNameNS(_, name) { return this.getElementsByTagName(name); },
    getElementsByClassName(names) { return listOf(native.query(this[ID], String(names).trim().split(/\s+/).map((n) => '.' + CSS.escape(n)).join(''), true), HTMLCollection); },
  };
  const mix = (target, ...sources) => { for (const s of sources) for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(s))) Object.defineProperty(target, k, { ...d, enumerable: false }); };

  class CharacterData extends Node {
    get data() { return native.text(this[ID]); }
    set data(value) {
      const text = value === null ? '' : String(value);
      const oldValue = observers.size ? native.text(this[ID]) : null;
      native.setText(this[ID], text); record('characterData', this, { oldValue });
    }
    get nodeValue() { return this.data; } set nodeValue(v) { this.data = v; }
    get textContent() { return this.data; } set textContent(v) { this.data = v; }
    get length() { return this.data.length; }
    substringData(o, c) { return this.data.substr(o, c); }
    appendData(d) { this.data += d; }
    insertData(o, d) { this.data = this.data.slice(0, o) + d + this.data.slice(o); }
    deleteData(o, c) { this.data = this.data.slice(0, o) + this.data.slice(o + c); }
    replaceData(o, c, d) { this.data = this.data.slice(0, o) + d + this.data.slice(o + c); }
  }
  mix(CharacterData.prototype, childMixin, siblingMixin);
  class Text extends CharacterData {
    constructor(data = '') { super(); return wrap(native.createText(String(data))); }
    get wholeText() { return this.data; }
    splitText(offset) { const rest = document.createTextNode(this.data.slice(offset)); this.data = this.data.slice(0, offset); if (this.parentNode) this.parentNode.insertBefore(rest, this.nextSibling); return rest; }
  }
  class Comment extends CharacterData { constructor(data = '') { super(); return wrap(native.createComment(String(data))); } }
  class DocumentFragment extends Node {
    constructor() { super(); return wrap(native.createFragment()); }
    getElementById(id) { return wrap(native.byId(this[ID], String(id))); }
  }
  mix(DocumentFragment.prototype, parentMixin);
  class ShadowRoot extends DocumentFragment {
    constructor() { super(); throw new TypeError('Illegal constructor'); }
    get host() { return wrap(native.host(this[ID])); }
    get mode() { return native.isClosed(this[ID]) ? 'closed' : 'open'; }
    get delegatesFocus() { return !!prop(this).focus; }
    get innerHTML() { return native.html(this[ID], false); }
    set innerHTML(v) { Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML').set.call(this, v); }
    setHTMLUnsafe(v) { this.innerHTML = v; } getHTML() { return this.innerHTML; }
    get activeElement() { let e = document.deepActive(); while (e && e.getRootNode() !== this) { const root = e.getRootNode(); e = root instanceof ShadowRoot ? root.host : null; } return e; }
    get styleSheets() { return allSheets(this); } get fullscreenElement() { return null; } get pointerLockElement() { return null; }
    elementFromPoint(x, y) { return pointed(x, y, this); } elementsFromPoint(x, y) { const e = pointed(x, y, this); return e ? [e] : []; } getSelection() { return selectionObject; } getAnimations() { return []; }
    get adoptedStyleSheets() { return adoptedList(this); } set adoptedStyleSheets(v) { adoptSheets(this, v); }
  }

  // ---- Stylesheets made by scripts ----
  const adopted = new Map();
  const adoptedList = (root) => {
    let list = adopted.get(root);
    if (!list) adopted.set(root, list = new Proxy([], { set(t, k, v) { t[k] = v; pushSheets(root); return true; }, deleteProperty(t, k) { delete t[k]; pushSheets(root); return true; } }));
    return list;
  };
  const pushSheets = (root) => { const list = adopted.get(root); if (list) native.adopt(root[ID], [...list].filter((s) => s instanceof CSSStyleSheet && !s.disabled).map((s) => s._text())); };
  const adoptSheets = (root, sheets) => {
    const next = [...sheets]; if (next.some((s) => !(s instanceof CSSStyleSheet))) throw new TypeError('not a CSSStyleSheet');
    const list = adoptedList(root); list.length = 0; list.push(...next); pushSheets(root);
  };
  // The rules of a stylesheet, as what comes before a block and the block, or null without one.
  const splitRules = (css) => {
    const list = []; let start = 0, open = -1, depth = 0, round = 0;
    for (let i = 0; i < css.length; i++) {
      const c = css[i];
      if (c === '\\') i++;
      else if (c === '/' && css[i + 1] === '*') { const end = css.indexOf('*/', i + 2), stop = end < 0 ? css.length : end + 2; css = css.slice(0, i) + ' ' + css.slice(stop); }
      else if (c === '"' || c === "'") { for (i++; i < css.length && css[i] !== c; i++) if (css[i] === '\\') i++; }
      else if (c === '(') round++; else if (c === ')') round = Math.max(0, round - 1);
      else if (c === '{') { if (!depth++) open = i; }
      else if (c === '}') { if (!depth) start = i + 1; else if (!--depth) { list.push([css.slice(start, open).trim(), css.slice(open + 1, i).trim()]); start = i + 1; round = 0; } }
      else if (c === ';' && !depth && !round) { const text = css.slice(start, i).trim(); if (text) list.push([text, null]); start = i + 1; }
    }
    if (depth) list.push([css.slice(start, open).trim(), css.slice(open + 1).trim()]); else if (css.slice(start).trim().startsWith('@import')) list.push([css.slice(start).trim(), null]);
    return list;
  };
  const ruleList = (rules) => { const list = rules.slice(); list.item = (i) => list[i] || null; return list; };
  const ruleStyle = (rule) => { const target = new CSSStyleDeclaration(); define(target, '_read', () => parseStyle(rule._block)); define(target, '_write', (map) => { rule._block = [...map].map(([n, [v, p]]) => `${n}: ${v}${p ? ' !' + p : ''};`).join(' '); rule._changed(); }); define(target, '_rule', rule); return styleProxy(target); };
  class CSSRule {
    constructor(sheet, parent, prelude, block) { define(this, '_prelude', prelude); define(this, '_block', block); this.parentStyleSheet = sheet; this.parentRule = parent; }
    _changed() { if (this.parentStyleSheet) this.parentStyleSheet._changed(); }
    get cssText() { return this._block === null ? this._prelude + ';' : `${this._prelude} { ${this._block} }`; } set cssText(_) { }
    get type() { return 0; }
  }
  Object.assign(CSSRule, { STYLE_RULE: 1, CHARSET_RULE: 2, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5, PAGE_RULE: 6, KEYFRAMES_RULE: 7, KEYFRAME_RULE: 8, SUPPORTS_RULE: 12 });
  class CSSStyleRule extends CSSRule { get type() { return 1; } get selectorText() { return this._prelude; } set selectorText(v) { define(this, '_prelude', String(v)); this._changed(); } get style() { return this._style || (define(this, '_style', ruleStyle(this)), this._style); } set style(v) { this.style.cssText = v; } get cssRules() { return ruleList([]); } }
  class CSSFontFaceRule extends CSSRule { get type() { return 5; } get style() { return this._style || (define(this, '_style', ruleStyle(this)), this._style); } }
  class CSSKeyframeRule extends CSSRule { get type() { return 8; } get keyText() { return this._prelude; } get style() { return this._style || (define(this, '_style', ruleStyle(this)), this._style); } }
  class CSSImportRule extends CSSRule { get type() { return 3; } get href() { const m = /(?:url\(\s*)?["']?([^"')\s]+)/.exec(this._prelude.slice(7)); return m ? m[1] : ''; } get media() { return { mediaText: '' }; } get styleSheet() { return null; } }
  class CSSGroupingRule extends CSSRule {
    get _list() { if (!this._rules) define(this, '_rules', parseRules(this._block || '', this.parentStyleSheet, this)); return this._rules; }
    get cssRules() { return ruleList(this._list); }
    get cssText() { return this._rules ? `${this._prelude} { ${this._rules.map((r) => r.cssText).join(' ')} }` : super.cssText; }
    insertRule(text, index = 0) { insertInto(this._list, text, index, this.parentStyleSheet, this); this._changed(); return index; } deleteRule(index) { deleteFrom(this._list, index); this._changed(); }
    get conditionText() { return this._prelude.replace(/^@[\w-]+\s*/, ''); }
  }
  class CSSMediaRule extends CSSGroupingRule { get type() { return 4; } get media() { return { mediaText: this.conditionText, length: 1, item: () => this.conditionText, toString: () => this.conditionText }; } }
  class CSSSupportsRule extends CSSGroupingRule { get type() { return 12; } } class CSSContainerRule extends CSSGroupingRule { } class CSSLayerBlockRule extends CSSGroupingRule { get name() { return this.conditionText; } } class CSSLayerStatementRule extends CSSRule { }
  class CSSKeyframesRule extends CSSGroupingRule { get type() { return 7; } get name() { return this.conditionText; } appendRule(text) { insertInto(this._list, text, this._list.length, this.parentStyleSheet, this); this._changed(); } findRule(key) { return this._list.find((r) => r.keyText === key) || null; } }
  const makeRule = (sheet, parent, prelude, block) => {
    const at = /^@([\w-]+)/.exec(prelude), name = at && at[1].toLowerCase().replace(/^-\w+-/, '');
    const Kind = !at ? (parent instanceof CSSKeyframesRule ? CSSKeyframeRule : CSSStyleRule) : block === null ? ({ import: CSSImportRule, layer: CSSLayerStatementRule }[name] || CSSRule) : ({ media: CSSMediaRule, supports: CSSSupportsRule, container: CSSContainerRule, layer: CSSLayerBlockRule, keyframes: CSSKeyframesRule, 'font-face': CSSFontFaceRule }[name] || CSSRule);
    return new Kind(sheet, parent, prelude, block);
  };
  const parseRules = (text, sheet, parent) => splitRules(text).filter(([p, b]) => p && (b !== null || p[0] === '@')).map(([p, b]) => makeRule(sheet, parent, p, b));
  const insertInto = (list, text, index, sheet, parent) => {
    const rules = parseRules(String(text), sheet, parent); if (!rules.length) throw new DOMException(`Failed to parse the rule '${text}'.`, 'SyntaxError');
    if (index > list.length || index < 0) throw new DOMException('The index is not in the list.', 'IndexSizeError'); list.splice(index, 0, rules[0]); return rules[0];
  };
  const deleteFrom = (list, index) => { if (index >= list.length || index < 0) throw new DOMException('The index is not in the list.', 'IndexSizeError'); list.splice(index, 1); };
  class CSSStyleSheet {
    constructor(options = {}) { define(this, '_rules', []); define(this, '_off', !!options.disabled); define(this, '_mediaText', typeof options.media === 'string' ? options.media : ''); this.ownerNode = null; this.ownerRule = null; this.parentStyleSheet = null; this.href = null; this.title = null; this.type = 'text/css'; }
    get media() { const sheet = this; return { get mediaText() { return sheet.ownerNode ? sheet.ownerNode.getAttribute('media') || '' : sheet._mediaText; }, set mediaText(v) { if (sheet.ownerNode) sheet.ownerNode.setAttribute('media', v); else { define(sheet, '_mediaText', v); sheet._changed(); } }, get length() { return this.mediaText ? 1 : 0; }, item() { return this.mediaText; }, toString() { return this.mediaText; } }; }
    get disabled() { return this._off; } set disabled(v) { if (this._off !== !!v) { define(this, '_off', !!v); this._changed(); } }
    _text() { const text = this._rules.map((r) => r.cssText).join('\n'); return this._mediaText && !this.ownerNode ? `@media ${this._mediaText} { ${text} }` : text; }
    _changed() { if (this.ownerNode) { if (this.ownerNode.isConnected) native.setSheet(this.ownerNode[ID], this._off ? '' : this._text()); } else for (const [root, list] of adopted) if (list.includes(this)) pushSheets(root); }
    replaceSync(text) { this._rules.splice(0, Infinity, ...parseRules(String(text), this, null)); this._changed(); }
    replace(text) { this.replaceSync(text); return Promise.resolve(this); }
    insertRule(text, index = 0) { const rule = insertInto(this._rules, text, index, this, null); if (this.ownerNode && !this._off && index === this._rules.length - 1 && this.ownerNode.isConnected) native.appendSheet(this.ownerNode[ID], rule.cssText); else this._changed(); return index; }
    deleteRule(index) { deleteFrom(this._rules, index); this._changed(); }
    addRule(selector, style, index = this._rules.length) { this.insertRule(`${selector} { ${style} }`, index); return -1; } removeRule(index = 0) { this.deleteRule(index); }
    get cssRules() { return ruleList(this._rules); } get rules() { return this.cssRules; }
  }
  // The stylesheet of a `style` or `link` element, read again when what it says has changed.
  const ownSheets = new WeakMap();
  const ownSheet = (node) => {
    if (!node.isConnected) return null;
    const link = node.localName === 'link'; if (link && !(node.rel || '').toLowerCase().split(/\s+/).includes('stylesheet')) return null;
    const source = native.sheetText(node[ID]); if (source === null || source === undefined) return null;
    let sheet = ownSheets.get(node); if (sheet && sheet._source === source) return sheet;
    sheet = new CSSStyleSheet(); sheet.ownerNode = node; sheet.href = link ? node.href : null; define(sheet, '_source', source); sheet._rules.push(...parseRules(source, sheet, null));
    ownSheets.set(node, sheet); return sheet;
  };
  const allSheets = (root) => { const list = []; for (const n of root.querySelectorAll('style, link[rel~="stylesheet" i]')) { const s = ownSheet(n); if (s) list.push(s); } list.item = (i) => list[i] || null; return list; };
  class DOMTokenList {
    constructor(element, attribute) { define(this, '_e', element); define(this, '_a', attribute); }
    get _list() { return [...new Set((this._e.getAttribute(this._a) || '').split(/\s+/).filter(Boolean))]; }
    _set(list) { this._e.setAttribute(this._a, list.join(' ')); }
    get length() { return this._list.length; }
    get value() { return this._e.getAttribute(this._a) || ''; } set value(v) { this._e.setAttribute(this._a, v); }
    item(i) { return this._list[i] || null; }
    contains(name) { return this._list.includes(name); }
    add(...names) { const list = this._list; let changed = false; for (const n of names) if (!list.includes(n)) { list.push(n); changed = true; } if (changed) this._set(list); }
    remove(...names) { const list = this._list, kept = list.filter((n) => !names.includes(n)); if (kept.length !== list.length) this._set(kept); }
    toggle(name, force) { const on = force === undefined ? !this.contains(name) : !!force; if (on) this.add(name); else this.remove(name); return on; }
    replace(a, b) { const list = this._list, i = list.indexOf(a); if (i < 0) return false; list[i] = b; this._set(list); return true; }
    supports() { return true; }
    forEach(f, self) { this._list.forEach(f, self); }
    keys() { return this._list.keys(); } values() { return this._list.values(); } entries() { return this._list.entries(); }
    [Symbol.iterator]() { return this._list[Symbol.iterator](); }
    toString() { return this.value; }
  }

  const kebab = (name) => name === 'cssFloat' ? 'float' : name.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()).replace(/^(webkit|moz|ms)-/, '-$1-');
  const parseStyle = (text) => {
    const out = new Map(); let part = '', depth = 0, quote = '';
    const flush = () => {
      const colon = part.indexOf(':');
      if (colon > 0) {
        let name = part.slice(0, colon).trim(), value = part.slice(colon + 1).trim(), priority = '';
        if (/!\s*important$/i.test(value)) { priority = 'important'; value = value.replace(/!\s*important$/i, '').trim(); }
        if (!name.startsWith('--')) name = name.toLowerCase();
        if (value) { out.delete(name); out.set(name, [value, priority]); }
      }
      part = '';
    };
    for (const c of text) {
      if (quote) { if (c === quote) quote = ''; } else if (c === '"' || c === "'") quote = c;
      else if (c === '(') depth++; else if (c === ')') depth--;
      else if (c === ';' && depth <= 0) { flush(); continue; }
      part += c;
    }
    flush();
    return out;
  };
  class CSSStyleDeclaration {
    getPropertyValue(name) { const e = this._read().get(name.startsWith('--') ? name : name.toLowerCase()); return e ? e[0] : ''; }
    getPropertyPriority(name) { const e = this._read().get(name); return e ? e[1] : ''; }
    setProperty(name, value, priority = '') {
      if (!name.startsWith('--')) name = name.toLowerCase();
      const map = this._read(); value = value === null || value === undefined ? '' : String(value).trim();
      if (value === '') { if (!map.delete(name)) return; } else map.set(name, [value, priority]);
      this._write(map);
    }
    removeProperty(name) { const old = this.getPropertyValue(name); this.setProperty(name, ''); return old; }
    item(i) { return [...this._read().keys()][i] || ''; }
    get length() { return this._read().size; }
    get cssText() { return [...this._read()].map(([n, [v, p]]) => `${n}: ${v}${p ? ' !' + p : ''};`).join(' '); }
    set cssText(text) { this._write(parseStyle(String(text))); }
    get parentRule() { return this._rule || null; }
  }
  const styleProxy = (target) => new Proxy(target, {
    get(t, name) { if (typeof name === 'symbol' || name in t) { const v = Reflect.get(t, name, t); return typeof v === 'function' ? v.bind(t) : v; } return /^\d+$/.test(name) ? t.item(+name) : t.getPropertyValue(kebab(name)); },
    set(t, name, value) { if (name === 'cssText') t.cssText = value; else t.setProperty(kebab(String(name)), value); return true; },
    has(t, name) { return typeof name === 'string' ? name in t || /^[a-zA-Z-]+$/.test(name) : name in t; },
  });
  const inlineStyles = new WeakMap();
  const inlineStyle = (element) => {
    let style = inlineStyles.get(element);
    if (!style) {
      const target = new CSSStyleDeclaration();
      define(target, '_read', () => parseStyle(native.attribute(element[ID], 'style') || ''));
      define(target, '_write', (map) => {
        const text = [...map].map(([n, [v, p]]) => `${n}: ${v}${p ? ' !' + p : ''};`).join(' ');
        if (text) element.setAttribute('style', text); else element.removeAttribute('style');
      });
      inlineStyles.set(element, style = styleProxy(target));
    }
    return style;
  };
  class DOMRectReadOnly {
    constructor(x = 0, y = 0, width = 0, height = 0) { this.x = x; this.y = y; this.width = width; this.height = height; }
    get left() { return Math.min(this.x, this.x + this.width); } get right() { return Math.max(this.x, this.x + this.width); }
    get top() { return Math.min(this.y, this.y + this.height); } get bottom() { return Math.max(this.y, this.y + this.height); }
    toJSON() { const { x, y, width, height, left, right, top, bottom } = this; return { x, y, width, height, left, right, top, bottom }; }
    static fromRect(r = {}) { return new this(r.x, r.y, r.width, r.height); }
  }
  class DOMRect extends DOMRectReadOnly { }
  const rectOf = (node) => native.rect(node[ID]);
  const computedPx = (node, name) => parseFloat(native.style(node[ID], name)) || 0;

  const namespaces = new WeakMap();
  const properties = new WeakMap();
  const prop = (element) => { let p = properties.get(element); if (!p) properties.set(element, p = {}); return p; };
  class Attr { constructor(owner, name) { this.ownerElement = owner; this.name = this.nodeName = this.localName = name; this.specified = true; this.namespaceURI = null; } get value() { return this.ownerElement.getAttribute(this.name); } set value(v) { this.ownerElement.setAttribute(this.name, v); } get nodeValue() { return this.value; } }
  class Element extends Node {
    get localName() { const name = native.name(this[ID]); return SVG_CASE[name] && this.namespaceURI === SVG_NS ? SVG_CASE[name] : name; }
    get tagName() { const n = this.localName; return this.namespaceURI === HTML_NS ? n.toUpperCase() : n; }
    get nodeName() { return this.tagName; }
    get prefix() { return null; }
    get namespaceURI() {
      const known = namespaces.get(this); if (known) return known;
      let ns = HTML_NS;
      for (let n = this; n && n.nodeType === 1; n = n.parentNode) { const name = native.name(n[ID]); if (name === 'svg') { ns = SVG_NS; break; } if (name === 'foreignobject' && n !== this) break; }
      return ns;
    }
    get id() { return this.getAttribute('id') || ''; } set id(v) { this.setAttribute('id', v); }
    get className() { return this.getAttribute('class') || ''; } set className(v) { this.setAttribute('class', v); }
    get classList() { const p = prop(this); return p.classList || (p.classList = new DOMTokenList(this, 'class')); }
    set classList(v) { this.className = v; }
    get slot() { return this.getAttribute('slot') || ''; } set slot(v) { this.setAttribute('slot', v); }
    get attributes() {
      const list = [], flat = native.attributes(this[ID]) || [];
      for (let i = 0; i < flat.length; i += 2) { const a = new Attr(this, flat[i]); list.push(a); }
      list.item = (i) => list[i] || null; list.getNamedItem = (n) => list.find((a) => a.name === n) || null;
      return list;
    }
    getAttribute(name) { return native.attribute(this[ID], String(name).toLowerCase()); }
    getAttributeNS(_, name) { return this.getAttribute(String(name).replace(/^.*:/, '')); }
    getAttributeNames() { return (native.attributes(this[ID]) || []).filter((_, i) => i % 2 === 0); }
    getAttributeNode(name) { return this.hasAttribute(name) ? new Attr(this, name) : null; }
    hasAttribute(name) { return this.getAttribute(name) !== null; }
    hasAttributeNS(_, name) { return this.hasAttribute(name); }
    hasAttributes() { return (native.attributes(this[ID]) || []).length > 0; }
    setAttribute(name, value) {
      name = String(name).toLowerCase(); value = String(value);
      if (!name || /[\s"'<>/=]/.test(name)) throw new DOMException(`'${name}' is not a valid attribute name.`, 'InvalidCharacterError');
      const definition = upgraded.get(this), watched = definition && definition.observed.has(name);
      const oldValue = observers.size || watched ? this.getAttribute(name) : null;
      native.setAttribute(this[ID], name, value);
      if (watched) react(this, 'attributeChangedCallback', name, oldValue, value, null);
      if (name === 'slot' || name === 'name') slotsMayChange();
      if ((name === 'width' || name === 'height') && this instanceof Canvas) { const p = prop(this); if (p.webgl) { native.canvasReset(this[ID]); p.webgl.resize(); } else if (p.context) p.context.reset(); else native.canvasReset(this[ID]); }
      record('attributes', this, { attributeName: name, oldValue });
      if ((name === 'src' || name === 'href' || name === 'srcset' || (name === 'poster' && this.localName === 'video')) && (this.isConnected || this instanceof Img)) {
        if (name === 'src' && this instanceof Media) { mediaOf(this).opened = ''; if (!mediaOf(this).paused || this.autoplay) mediaPlay(this).catch(() => { }); }
        activate(this);
      }
    }
    setAttributeNS(_, name, value) { this.setAttribute(String(name).replace(/^xlink:/, ''), value); }
    setAttributeNode(attr) { this.setAttribute(attr.name, attr.value); }
    removeAttribute(name) {
      name = String(name).toLowerCase(); const oldValue = this.getAttribute(name); if (oldValue === null) return;
      native.removeAttribute(this[ID], name); record('attributes', this, { attributeName: name, oldValue });
      const definition = upgraded.get(this); if (definition && definition.observed.has(name)) react(this, 'attributeChangedCallback', name, oldValue, null, null);
      if (name === 'slot' || name === 'name') slotsMayChange();
    }
    removeAttributeNS(_, name) { this.removeAttribute(name); }
    toggleAttribute(name, force) { const on = force === undefined ? !this.hasAttribute(name) : !!force; if (on) { if (!this.hasAttribute(name)) this.setAttribute(name, ''); } else this.removeAttribute(name); return on; }
    matches(selector) { const result = native.matches(this[ID], String(selector)); if (result === null) throw new DOMException(`'${selector}' is not a valid selector.`, 'SyntaxError'); return result; }
    webkitMatchesSelector(s) { return this.matches(s); }
    closest(selector) { for (let n = this; n && n.nodeType === 1; n = n.parentNode) if (n.matches(selector)) return n; return null; }
    get innerHTML() { return native.html(this[ID], false); }
    set innerHTML(value) {
      const removedNodes = observers.size ? this.childNodes : [], leaving = customsUnder(this);
      native.setHtml(this[ID], value === null ? '' : String(value));
      removed(leaving);
      record('childList', this, { addedNodes: observers.size ? this.childNodes : [], removedNodes });
      // Scripts inserted as markup never run, even if attached later, but pictures and stylesheets load.
      for (const node of scriptsIn(this)) prop(node).started = true;
      if (this.isConnected) inserted(this.childNodes);
    }
    get outerHTML() { return native.html(this[ID], true); }
    set outerHTML(value) { const t = document.createElement('div'); t.innerHTML = value; this.replaceWith(...t.childNodes); }
    insertAdjacentElement(where, element) {
      switch (where.toLowerCase()) {
        case 'beforebegin': this.before(element); break; case 'afterbegin': this.prepend(element); break;
        case 'beforeend': this.append(element); break; case 'afterend': this.after(element); break;
      }
      return element;
    }
    insertAdjacentText(where, text) { this.insertAdjacentElement(where, document.createTextNode(text)); }
    insertAdjacentHTML(where, html) { const t = document.createElement('div'); t.innerHTML = html; const f = document.createDocumentFragment(); f.append(...t.childNodes); this.insertAdjacentElement(where, f); }
    getBoundingClientRect() { const r = rectOf(this); return r ? new DOMRect(...r) : new DOMRect(); }
    getClientRects() { const r = rectOf(this); return r ? [new DOMRect(...r)] : []; }
    get clientWidth() { if (this === document.documentElement) return native.viewport()[0]; const r = rectOf(this); return r ? Math.round(r[2] - computedPx(this, 'border-left-width') - computedPx(this, 'border-right-width')) : 0; }
    get clientHeight() { if (this === document.documentElement) return native.viewport()[1]; const r = rectOf(this); return r ? Math.round(r[3] - computedPx(this, 'border-top-width') - computedPx(this, 'border-bottom-width')) : 0; }
    get clientTop() { return computedPx(this, 'border-top-width'); } get clientLeft() { return computedPx(this, 'border-left-width'); }
    get scrollWidth() { return this.clientWidth; }
    get scrollHeight() { if (this === document.documentElement || this === document.body) return Math.max(Math.round(native.contentHeight()), native.viewport()[1]); const s = native.elementScroll(this[ID]); return s ? Math.round(s[2]) : this.clientHeight; }
    get scrollTop() { if (this === document.documentElement) return native.scroll()[1]; const s = native.elementScroll(this[ID]); return s ? s[0] : prop(this).scrollTop || 0; }
    set scrollTop(v) {
      if (this === document.documentElement) return global.scrollTo(0, v);
      const before = this.scrollTop, now = native.setElementScroll(this[ID], +v || 0);
      if (now === null) prop(this).scrollTop = +v || 0; else if (now !== before) addTimer(hooks.elementScrolled, 0, false, [this[ID]]);
    }
    get scrollLeft() { return prop(this).scrollLeft || 0; } set scrollLeft(v) { prop(this).scrollLeft = +v || 0; }
    scrollTo(x, y) { if (this === document.documentElement) global.scrollTo(x, y); else if (typeof x === 'object') { if (x.top !== undefined) this.scrollTop = x.top; } else this.scrollTop = y; }
    scroll(x, y) { this.scrollTo(x, y); }
    scrollBy(x, y) { const top = typeof x === 'object' ? x.top || 0 : y; this.scrollTop = this.scrollTop + top; }
    scrollIntoView(how) {
      // Each box around it that scrolls by itself is scrolled first, then the page.
      const block = typeof how === 'object' && how ? how.block || 'start' : how === false ? 'end' : 'start';
      const along = (r, top, height) => block === 'end' ? r[1] + r[3] - (top + height) : block === 'center' ? r[1] + r[3] / 2 - (top + height / 2)
        : block === 'nearest' ? (r[1] < top ? r[1] - top : r[1] + r[3] > top + height ? r[1] + r[3] - (top + height) : 0) : r[1] - top;
      for (let box = this.parentElement; box && box !== document.body && box !== document.documentElement; box = box.parentElement) {
        const s = native.elementScroll(box[ID]); const r = rectOf(this), b = rectOf(box);
        if (!s || s[2] <= s[1] || !r || !b) continue;
        box.scrollTop = s[0] + along(r, b[1] + computedPx(box, 'border-top-width'), s[1]);
      }
      const r = rectOf(this); if (r) global.scrollTo(0, native.scroll()[1] + along(r, 0, native.viewport()[1]));
    }
    checkVisibility() { return native.style(this[ID], 'display') !== 'none' && !!rectOf(this); }
    attachShadow(init) {
      if (!init || !/^(open|closed)$/.test(init.mode)) throw new TypeError('a mode of "open" or "closed" is needed');
      const id = native.attachShadow(this[ID], init.mode === 'closed');
      if (id < 0) throw new DOMException('This element cannot have a shadow root, or already has one.', 'NotSupportedError');
      shadowsUsed = true; rootRefs.add(id); slotsMayChange(); const root = wrap(id); prop(root).focus = !!init.delegatesFocus; return root;
    }
    get shadowRoot() { if (!shadowsUsed) return null; const id = native.shadow(this[ID]); return id >= 0 && !native.isClosed(id) ? wrap(id) : null; }
    get part() { return new DOMTokenList(this, 'part'); }
    setHTMLUnsafe(html) { this.innerHTML = html; }
    setPointerCapture() { } releasePointerCapture() { } hasPointerCapture() { return false; }
    requestFullscreen() { return Promise.reject(new TypeError('not supported')); }
    animate() { return { finished: Promise.resolve(), cancel() { }, play() { }, pause() { }, finish() { }, addEventListener() { }, removeEventListener() { }, onfinish: null, playState: 'finished' }; }
    getAnimations() { return []; }
  }
  mix(Element.prototype, parentMixin, childMixin, siblingMixin);
  addHandlers(Element.prototype, HANDLED);

  class HTMLElement extends Element {
    constructor() {
      const definition = constructors.get(new.target);
      if (!definition) throw new TypeError('Illegal constructor');
      const waiting = definition.stack.at(-1);
      if (waiting) { Object.setPrototypeOf(waiting, new.target.prototype); return waiting; }
      const id = native.createElement(definition.name), made = Object.create(new.target.prototype);
      define(made, ID, id); wrappers.set(id, made); namespaces.set(made, HTML_NS); upgraded.set(made, definition); native.setDefined(id);
      return made;
    }
    attachInternals() { return new ElementInternals(this); }
    get style() { return inlineStyle(this); } set style(v) { this.setAttribute('style', v); }
    get dataset() {
      const element = this, key = (n) => 'data-' + n.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
      return new Proxy({}, {
        get: (_, n) => typeof n === 'string' ? element.getAttribute(key(n)) ?? undefined : undefined,
        set: (_, n, v) => { element.setAttribute(key(n), v); return true; },
        has: (_, n) => typeof n === 'string' && element.hasAttribute(key(n)),
        deleteProperty: (_, n) => { element.removeAttribute(key(n)); return true; },
        ownKeys: () => element.getAttributeNames().filter((n) => n.startsWith('data-')).map((n) => n.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())),
        getOwnPropertyDescriptor: (_, n) => element.hasAttribute(key(n)) ? { value: element.getAttribute(key(n)), writable: true, enumerable: true, configurable: true } : undefined,
      });
    }
    // What it shows as text; what is not shown at all gives all of its text, as browsers do.
    get innerText() { const shown = native.innerText(this[ID]); return shown === null || shown === undefined ? this.textContent : shown; }
    // Lines become line breaks, as typing them would.
    set innerText(v) { const lines = String(v ?? '').split(/\r\n|\r|\n/); this.textContent = ''; lines.forEach((line, i) => { if (i) this.appendChild(document.createElement('br')); if (line) this.appendChild(document.createTextNode(line)); }); }
    get outerText() { return this.innerText; }
    get offsetWidth() { const r = rectOf(this); return r ? Math.round(r[2]) : 0; }
    get offsetHeight() { const r = rectOf(this); return r ? Math.round(r[3]) : 0; }
    get offsetParent() {
      if (!rectOf(this) || native.style(this[ID], 'position') === 'fixed') return null;
      for (let p = this.parentElement; p; p = p.parentElement) if (p === document.body || native.style(p[ID], 'position') !== 'static') return p;
      return null;
    }
    get offsetTop() { const r = rectOf(this), p = this.offsetParent, q = p && rectOf(p); return r ? Math.round(r[1] - (q ? q[1] : -native.scroll()[1])) : 0; }
    get offsetLeft() { const r = rectOf(this), p = this.offsetParent, q = p && rectOf(p); return r ? Math.round(r[0] - (q ? q[0] : 0)) : 0; }
    get tabIndex() { const v = parseInt(this.getAttribute('tabindex'), 10); return isNaN(v) ? (/^(a|button|input|select|textarea)$/.test(this.localName) ? 0 : -1) : v; }
    set tabIndex(v) { this.setAttribute('tabindex', v); }
    get isContentEditable() { return this.getAttribute('contenteditable') === 'true' || this.getAttribute('contenteditable') === ''; }
    get contentEditable() { return this.getAttribute('contenteditable') || 'inherit'; } set contentEditable(v) { this.setAttribute('contenteditable', v); }
    focus() { moveFocus(this); }
    blur() { if (activeElement === this) moveFocus(null); }
    click() { if (this.disabled || !activateClick(this, {})) return; const link = this.closest('a[href]'); if (link) followLink(link); }
    showPopover() { } hidePopover() { }
  }
  class ElementInternals {
    constructor(target) { define(this, '_t', target); this.states = new Set(); this.validity = { valid: true }; this.validationMessage = ''; this.willValidate = true; }
    get shadowRoot() { const id = native.shadow(this._t[ID]); return id >= 0 ? wrap(id) : null; }
    get form() { return this._t.closest('form'); } get labels() { return []; }
    setFormValue(value) { prop(this._t).formValue = value; } setValidity(flags = {}, message = '') { this.validationMessage = message; this.validity = { ...flags, valid: !Object.values(flags).some(Boolean) }; }
    checkValidity() { return this.validity.valid; } reportValidity() { return this.validity.valid; }
  }
  class SVGElement extends Element {
    get style() { return inlineStyle(this); }
    get className() { const e = this; return { get baseVal() { return e.getAttribute('class') || ''; }, set baseVal(v) { e.setAttribute('class', v); }, get animVal() { return e.getAttribute('class') || ''; } }; }
    get dataset() { return Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'dataset').get.call(this); }
    get ownerSVGElement() { return this.closest('svg'); }
    focus() { } blur() { }
    getBBox() { const r = rectOf(this); return r ? new DOMRect(0, 0, r[2], r[3]) : new DOMRect(); }
    getTotalLength() { return 0; }
  }

  const reflect = (Class, strings = {}, booleans = {}, numbers = {}) => {
    for (const [name, attribute] of Object.entries(strings)) Object.defineProperty(Class.prototype, name, { configurable: true, enumerable: true, get() { return this.getAttribute(attribute) || ''; }, set(v) { this.setAttribute(attribute, v); } });
    for (const [name, attribute] of Object.entries(booleans)) Object.defineProperty(Class.prototype, name, { configurable: true, enumerable: true, get() { return this.hasAttribute(attribute); }, set(v) { this.toggleAttribute(attribute, !!v); } });
    for (const [name, attribute] of Object.entries(numbers)) Object.defineProperty(Class.prototype, name, { configurable: true, enumerable: true, get() { return parseInt(this.getAttribute(attribute), 10) || 0; }, set(v) { this.setAttribute(attribute, v); } });
  };
  const same = (names) => Object.fromEntries(names.split(' ').map((n) => [n, n.toLowerCase()]));
  const urlProperty = (Class, name) => Object.defineProperty(Class.prototype, name, {
    configurable: true, enumerable: true,
    get() { const v = this.getAttribute(name); return v === null ? '' : native.resolve(document.baseURI, v) ?? v; },
    set(v) { this.setAttribute(name, v); },
  });
  reflect(HTMLElement, same('title lang dir accessKey role'), same('hidden inert autofocus'));
  reflect(HTMLElement, { nonce: 'nonce', enterKeyHint: 'enterkeyhint', inputMode: 'inputmode' }, { draggable: 'draggable' });

  const classes = {};
  const element = (name, tags, strings = '', booleans = '', numbers = '', Base = HTMLElement) => {
    const Class = { [name]: class extends Base { } }[name];
    reflect(Class, same(strings).hasOwnProperty('') ? {} : same(strings), booleans ? same(booleans) : {}, numbers ? same(numbers) : {});
    for (const tag of tags.split(' ').filter(Boolean)) classes[tag] = Class;
    define(global, name, Class);
    return Class;
  };
  element('HTMLHtmlElement', 'html'); element('HTMLHeadElement', 'head'); element('HTMLBodyElement', 'body');
  element('HTMLDivElement', 'div'); element('HTMLSpanElement', 'span'); element('HTMLParagraphElement', 'p');
  element('HTMLHeadingElement', 'h1 h2 h3 h4 h5 h6'); element('HTMLUListElement', 'ul'); element('HTMLOListElement', 'ol'); element('HTMLLIElement', 'li');
  element('HTMLPreElement', 'pre'); element('HTMLBRElement', 'br'); element('HTMLHRElement', 'hr'); element('HTMLDListElement', 'dl');
  element('HTMLTableElement', 'table'); element('HTMLTableSectionElement', 'tbody thead tfoot'); element('HTMLTableRowElement', 'tr');
  element('HTMLTableCellElement', 'td th', '', '', 'colSpan rowSpan'); element('HTMLTableColElement', 'col colgroup'); element('HTMLTableCaptionElement', 'caption');
  element('HTMLTitleElement', 'title'); element('HTMLMetaElement', 'meta', 'name content media'); element('HTMLBaseElement', 'base');
  Object.defineProperties(element('HTMLStyleElement', 'style', 'media type').prototype, { sheet: { get() { return ownSheet(this); } }, disabled: { get() { const s = ownSheet(this); return !!s && s.disabled; }, set(v) { const s = ownSheet(this); if (s) s.disabled = v; } } }); element('HTMLDetailsElement', 'details', '', 'open'); element('HTMLPictureElement', 'picture');
  element('HTMLFieldSetElement', 'fieldset', 'name', 'disabled'); element('HTMLLegendElement', 'legend'); element('HTMLOptGroupElement', 'optgroup', 'label', 'disabled');
  element('HTMLProgressElement', 'progress'); element('HTMLMeterElement', 'meter'); element('HTMLOutputElement', 'output'); element('HTMLDataListElement', 'datalist');
  element('HTMLQuoteElement', 'q blockquote'); element('HTMLModElement', 'ins del'); element('HTMLTimeElement', 'time', 'dateTime'); element('HTMLMapElement', 'map'); element('HTMLAreaElement', 'area');
  element('HTMLUnknownElement', ''); element('HTMLEmbedElement', 'embed'); element('HTMLObjectElement', 'object'); element('HTMLSourceElement', 'source'); element('HTMLTrackElement', 'track');
  const Label = element('HTMLLabelElement', 'label'); reflect(Label, { htmlFor: 'for' });
  Object.defineProperty(Label.prototype, 'control', { get() { return this.htmlFor ? document.getElementById(this.htmlFor) : this.querySelector('input, select, textarea, button'); } });
  const Dialog = element('HTMLDialogElement', 'dialog', '', 'open');
  Object.assign(Dialog.prototype, { show() { this.open = true; }, showModal() { this.open = true; }, close() { if (this.open) { this.open = false; this.dispatchEvent(new Event('close')); } } });
  const Template = element('HTMLTemplateElement', 'template');
  Object.defineProperty(Template.prototype, 'content', { get() { return wrap(native.content(this[ID])); } });
  const Slot = element('HTMLSlotElement', 'slot', 'name');
  Object.assign(Slot.prototype, {
    assignedNodes(options) {
      const own = native.assignedNodes(this[ID]) || [], flatten = options && options.flatten;
      let nodes = listOf(own); if (flatten && !nodes.length) nodes = this.childNodes;
      return flatten ? [...nodes].flatMap((n) => n instanceof Slot && n.getRootNode() instanceof ShadowRoot ? n.assignedNodes({ flatten: true }) : [n]) : [...nodes];
    },
    assignedElements(options) { return this.assignedNodes(options).filter((n) => n.nodeType === 1); },
  });
  const Anchor = element('HTMLAnchorElement', 'a', 'target rel download hreflang type referrerPolicy'); urlProperty(Anchor, 'href');
  for (const part of ['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin']) Object.defineProperty(Anchor.prototype, part, { get() { try { return new URL(this.href)[part]; } catch (_) { return ''; } } });
  Anchor.prototype.toString = function () { return this.href; };
  const Link = element('HTMLLinkElement', 'link', 'rel type media as crossOrigin integrity', 'disabled'); urlProperty(Link, 'href'); Object.defineProperty(Link.prototype, 'sheet', { get() { return ownSheet(this); } });
  Object.defineProperties(Link.prototype, { relList: { get() { return new DOMTokenList(this, 'rel'); } } });
  const Script = element('HTMLScriptElement', 'script', 'type charset crossOrigin integrity', 'defer noModule'); urlProperty(Script, 'src');
  Object.defineProperties(Script.prototype, { text: { get() { return this.textContent; }, set(v) { this.textContent = v; } }, async: { get() { return this.hasAttribute('async') || !!prop(this).async; }, set(v) { prop(this).async = !!v; this.toggleAttribute('async', !!v); } } });
  define(Script, 'supports', (type) => type === 'classic' || type === 'module');
  const Img = element('HTMLImageElement', 'img', 'alt srcset sizes crossOrigin loading decoding useMap referrerPolicy fetchPriority', 'isMap'); urlProperty(Img, 'src');
  for (const [name, index] of [['naturalWidth', 0], ['naturalHeight', 1]]) Object.defineProperty(Img.prototype, name, { get() { const s = native.imageSize(this[ID]); return s ? s[index] : 0; } });
  for (const [name, index] of [['width', 2], ['height', 3]]) Object.defineProperty(Img.prototype, name, { get() { const r = rectOf(this); if (r) return Math.round(r[index]); const set = parseInt(this.getAttribute(name), 10); return set >= 0 ? set : index === 2 ? this.naturalWidth : this.naturalHeight; }, set(v) { this.setAttribute(name, v); } });
  Object.defineProperties(Img.prototype, { complete: { get() { const p = prop(this); return !this.getAttribute('src') || !!p.loaded || !!p.failed; } }, currentSrc: { get() { const s = native.pictureSource(this[ID]); try { return s ? new URL(s, document.baseURI).href : ''; } catch (_) { return s; } } } });
  Img.prototype.decode = function () { return Promise.resolve(); };
  const IFrame = element('HTMLIFrameElement', 'iframe', 'name allow sandbox srcdoc loading'); urlProperty(IFrame, 'src'); Object.defineProperties(IFrame.prototype, { contentWindow: { get() { return frameWindow(this); } }, contentDocument: { get() { const open = native.windowOf(this[ID]); return open ? open.document : null; } }, getSVGDocument: { value() { return null; } }, sandbox: { get() { return new DOMTokenList(this, 'sandbox'); }, set(v) { this.setAttribute('sandbox', v); } } });
  
  const Media = element('HTMLMediaElement', '', 'preload crossOrigin', 'autoplay loop controls'); urlProperty(Media, 'src');
  // ---- Playing ----
  // A program of the browser's own plays what an element names, sound and all, and hands back
  // its pictures; what it says becomes the element's events.
  const mediaPlayable = !WORKER && native.mediaAvailable();
  const PLAYABLE = /^(?:(?:video|audio)\/(?:mp4|quicktime|x-m4v|mpeg|mp3|aac|x-m4a|wav|x-wav|aiff|x-aiff|3gpp)|application\/(?:vnd\.apple\.mpegurl|x-mpegurl)|audio\/mpegurl)$/i;
  const canPlay = (type) => {
    const base = String(type).split(';')[0].trim().toLowerCase();
    if (!mediaPlayable || !PLAYABLE.test(base)) return '';
    if (!/codecs\s*=/i.test(type)) return 'maybe';
    return /vp8|vp9|vp09|av01|opus|vorbis|theora/i.test(type) ? '' : 'probably';
  };
  class MediaError { constructor(code, message) { this.code = code; this.message = message; } }
  Object.assign(MediaError, { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 });
  class TimeRanges { constructor(ranges) { define(this, '_r', ranges); } get length() { return this._r.length; } start(i) { if (!(i in this._r)) throw new DOMException('Index out of range.', 'IndexSizeError'); return this._r[i][0]; } end(i) { if (!(i in this._r)) throw new DOMException('Index out of range.', 'IndexSizeError'); return this._r[i][1]; } }
  let gestured = -Infinity;
  const mediaByNode = new Map();
  const mediaOf = (e) => { const p = prop(e); if (!p.media) p.media = { paused: true, ended: false, time: 0, duration: NaN, width: 0, height: 0, volume: 1, muted: e.hasAttribute('muted'), rate: 1, ready: 0, network: 0, error: null, opened: '', waiting: [], seeking: false }; return p.media; };
  const mediaFire = (e, type) => e.dispatchEvent(new Event(type));
  const mediaSource = (e) => {
    const src = e.getAttribute('src'); if (src) return src;
    for (const source of e.children) if (source.localName === 'source') { const type = source.getAttribute('type'); if (source.getAttribute('src') && (!type || canPlay(type))) return source.getAttribute('src'); }
    return '';
  };
  const settleWaiting = (e, error) => { const s = mediaOf(e), waiting = s.waiting; s.waiting = []; for (const w of waiting) error ? w.reject(error) : w.resolve(); };
  const tell = (e, ...parts) => native.mediaTell(e[ID], parts.join('\t'));
  // Opens what the element names, if that is new, and says whether there is something to play.
  const mediaOpen = (e) => {
    const s = mediaOf(e), src = mediaSource(e);
    let absolute = ''; try { absolute = src ? new URL(src, document.baseURI).href : ''; } catch (_) { /* nothing to play */ }
    if (absolute === s.opened && (s.ready || s.network === 2)) return !!absolute && !s.error;
    Object.assign(s, { opened: absolute, ready: 0, duration: NaN, time: 0, ended: false, error: null, width: 0, height: 0 });
    if (!absolute) { native.mediaClose(e[ID]); s.network = 0; return false; }
    mediaByNode.set(e[ID], e); s.network = 2; mediaFire(e, 'loadstart');
    if (!mediaPlayable || !native.mediaOpen(e[ID], absolute)) {
      s.network = 3; s.error = new MediaError(4, 'The media could not be played.');
      addTimer(() => { mediaFire(e, 'error'); settleWaiting(e, new DOMException('The element has no supported sources.', 'NotSupportedError')); }, 0, false, []);
      return false;
    }
    tell(e, 'muted', s.muted ? 1 : 0); tell(e, 'volume', s.volume); tell(e, 'loop', e.loop ? 1 : 0); tell(e, 'rate', s.rate);
    return true;
  };
  // Media with sound starts only when someone has just done something on the page.
  const mayPlay = (e) => { const s = mediaOf(e); return s.muted || s.volume === 0 || performance.now() - gestured < 5000; };
  const mediaPlay = (e) => new Promise((resolve, reject) => {
    const s = mediaOf(e);
    if (!mayPlay(e)) { reject(new DOMException("play() failed because the user didn't interact with the document first.", 'NotAllowedError')); return; }
    if (!mediaOpen(e)) { if (s.error || !mediaPlayable) { reject(new DOMException('The element has no supported sources.', 'NotSupportedError')); return; } }
    if (s.ended) { s.ended = false; s.time = 0; tell(e, 'seek', 0); }
    s.waiting.push({ resolve, reject });
    if (s.paused) { s.paused = false; mediaFire(e, 'play'); }
    tell(e, 'play');
  });
  const mediaActivated = (e) => {
    if (!e.isConnected || !mediaPlayable) return;
    const s = mediaOf(e);
    if (e.localName === 'video') {
      const poster = e.getAttribute('poster'), p = prop(e);
      if (poster && p.poster !== poster && !s.width) { p.poster = poster; try { native.load(e[ID], 'picture', new URL(poster, document.baseURI).href, ''); } catch (_) { /* no poster */ } }
    }
    if (e.autoplay && s.paused && mediaSource(e)) { mediaPlay(e).catch(() => { }); return; }
    const preload = (e.getAttribute('preload') || '').toLowerCase();
    if (preload === 'auto' || preload === 'metadata') mediaOpen(e);
  };
  Object.defineProperties(Media.prototype, {
    paused: { get() { return mediaOf(this).paused; } }, ended: { get() { return mediaOf(this).ended; } },
    duration: { get() { return mediaOf(this).duration; } }, readyState: { get() { return mediaOf(this).ready; } }, networkState: { get() { return mediaOf(this).network; } },
    error: { get() { return mediaOf(this).error; } }, seeking: { get() { return mediaOf(this).seeking; } }, currentSrc: { get() { return mediaOf(this).opened; } },
    currentTime: {
      get() { return mediaOf(this).time; },
      set(v) { const s = mediaOf(this), t = Math.max(0, +v || 0); s.time = t; s.ended = false; if (!s.opened) return; s.seeking = true; mediaFire(this, 'seeking'); tell(this, 'seek', t); },
    },
    volume: {
      get() { return mediaOf(this).volume; },
      set(v) { v = +v; if (!(v >= 0 && v <= 1)) throw new DOMException(`The volume provided (${v}) is outside the range [0, 1].`, 'IndexSizeError'); const s = mediaOf(this); if (s.volume === v) return; s.volume = v; tell(this, 'volume', v); mediaFire(this, 'volumechange'); },
    },
    muted: { get() { return mediaOf(this).muted; }, set(v) { const s = mediaOf(this); if (s.muted === !!v) return; s.muted = !!v; tell(this, 'muted', s.muted ? 1 : 0); mediaFire(this, 'volumechange'); } },
    defaultMuted: { get() { return this.hasAttribute('muted'); }, set(v) { this.toggleAttribute('muted', !!v); } },
    playbackRate: { get() { return mediaOf(this).rate; }, set(v) { const s = mediaOf(this); s.rate = +v || 1; tell(this, 'rate', s.rate); mediaFire(this, 'ratechange'); } },
    defaultPlaybackRate: { get() { return 1; }, set() { } },
    buffered: { get() { const s = mediaOf(this); return new TimeRanges(s.ready && isFinite(s.duration) ? [[0, s.duration]] : []); } },
    seekable: { get() { const s = mediaOf(this); return new TimeRanges(s.ready && isFinite(s.duration) ? [[0, s.duration]] : []); } },
    played: { get() { return new TimeRanges([]); } },
    textTracks: { get() { return Object.assign([], { addEventListener: quiet, removeEventListener: quiet, getTrackById: () => null }); } },
    srcObject: { get() { return null; }, set(v) { if (v) throw new DOMException('Media streams are not supported.', 'NotSupportedError'); } },
  });
  Object.assign(Media.prototype, {
    play() { return mediaPlay(this); },
    pause() { const s = mediaOf(this); if (s.opened) tell(this, 'pause'); if (s.paused) return; s.paused = true; mediaFire(this, 'timeupdate'); mediaFire(this, 'pause'); settleWaiting(this, new DOMException('The play() request was interrupted by a call to pause().', 'AbortError')); },
    load() { const s = mediaOf(this); if (!s.paused) this.pause(); s.opened = ''; s.network = 0; mediaFire(this, 'emptied'); mediaOpen(this); if (this.autoplay) mediaPlay(this).catch(() => { }); },
    canPlayType(type) { return canPlay(type); },
    fastSeek(time) { this.currentTime = time; },
    addTextTrack() { return { mode: 'disabled', cues: [], addCue() { }, removeCue() { }, addEventListener: quiet, removeEventListener: quiet }; },
    captureStream() { throw new DOMException('Streams are not supported.', 'NotSupportedError'); },
  });
  for (const [name, value] of Object.entries({ NETWORK_EMPTY: 0, NETWORK_IDLE: 1, NETWORK_LOADING: 2, NETWORK_NO_SOURCE: 3, HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4 })) { define(Media, name, value); define(Media.prototype, name, value); }
  const Video = element('HTMLVideoElement', 'video', 'poster', 'playsInline', '', Media); element('HTMLAudioElement', 'audio', '', '', '', Media);
  Object.defineProperties(Video.prototype, { videoWidth: { get() { return mediaOf(this).width; } }, videoHeight: { get() { return mediaOf(this).height; } } });
  Video.prototype.getVideoPlaybackQuality = function () { return { totalVideoFrames: 0, droppedVideoFrames: 0, corruptedVideoFrames: 0, creationTime: performance.now() }; };
  Video.prototype.requestVideoFrameCallback = function (f) { return requestAnimationFrame((now) => f(now, { mediaTime: mediaOf(this).time, presentationTime: now, expectedDisplayTime: now, width: mediaOf(this).width, height: mediaOf(this).height, presentedFrames: 0 })); };
  Video.prototype.cancelVideoFrameCallback = function (id) { cancelAnimationFrame(id); };
  // What the program that plays says.
  const mediaNews = (id, line) => {
    const e = mediaByNode.get(id); if (!e) return;
    const s = mediaOf(e), [what, ...rest] = line.split('\t');
    switch (what) {
      case 'meta': {
        const duration = rest[0] === 'inf' ? Infinity : +rest[0], [width, height] = [+rest[1] || 0, +rest[2] || 0];
        const first = !s.ready, resized = width !== s.width || height !== s.height;
        Object.assign(s, { duration, width, height, ready: 4, network: 1 });
        if (first) { for (const type of ['durationchange', 'loadedmetadata', 'loadeddata', 'canplay', 'canplaythrough']) mediaFire(e, type); }
        if (resized && e.localName === 'video') mediaFire(e, 'resize');
        if (first && !s.paused) tell(e, 'play');
        return;
      }
      case 'playing': if (!s.paused) { mediaFire(e, 'playing'); settleWaiting(e); } return;
      case 'waiting': if (!s.paused) mediaFire(e, 'waiting'); return;
      case 'time': {
        s.time = +rest[0] || 0;
        if (s.seeking) { s.seeking = false; mediaFire(e, 'seeked'); }
        mediaFire(e, 'timeupdate'); return;
      }
      case 'ended': {
        if (e.loop) return;
        Object.assign(s, { ended: true, paused: true }); if (isFinite(s.duration)) s.time = s.duration;
        mediaFire(e, 'timeupdate'); mediaFire(e, 'pause'); mediaFire(e, 'ended'); return;
      }
      case 'error': {
        s.error = new MediaError(rest.join(' ').includes('network') ? 2 : 4, rest.join(' ')); s.network = 3; s.paused = true;
        mediaFire(e, 'error'); settleWaiting(e, new DOMException(s.error.message || 'The media could not be played.', 'NotSupportedError')); return;
      }
    }
  };
  // ---- Canvas ----
  const f64 = (list) => new Float64Array(list);
  class DOMMatrixReadOnly {
    constructor(init) {
      const m = init === undefined ? [1, 0, 0, 1, 0, 0] : typeof init === 'string' ? ((/matrix\(([^)]*)\)/.exec(init) || [0, '1,0,0,1,0,0'])[1].split(',').map(Number)) : [...init];
      if (m.length === 16) m.splice(0, 16, m[0], m[1], m[4], m[5], m[12], m[13]);
      if (m.length !== 6) throw new TypeError('a matrix takes 6 or 16 numbers');
      [this.a, this.b, this.c, this.d, this.e, this.f] = m;
    }
    get m11() { return this.a; } get m12() { return this.b; } get m21() { return this.c; } get m22() { return this.d; } get m41() { return this.e; } get m42() { return this.f; }
    get is2D() { return true; } get isIdentity() { return this._m().join() === '1,0,0,1,0,0'; }
    _m() { return [this.a, this.b, this.c, this.d, this.e, this.f]; }
    multiply(o) { return new DOMMatrix(times(this._m(), matrixOf(o))); }
    translate(x = 0, y = 0) { return new DOMMatrix(times(this._m(), [1, 0, 0, 1, x, y])); }
    scale(x = 1, y = x) { return new DOMMatrix(times(this._m(), [x, 0, 0, y, 0, 0])); }
    rotate(deg = 0) { const t = deg * Math.PI / 180; return new DOMMatrix(times(this._m(), [Math.cos(t), Math.sin(t), -Math.sin(t), Math.cos(t), 0, 0])); }
    inverse() { return new DOMMatrix(inverted(this._m()) || [NaN, NaN, NaN, NaN, NaN, NaN]); }
    transformPoint(p = {}) { const [x, y] = mapped(this._m(), p.x || 0, p.y || 0); return { x, y, z: 0, w: 1 }; }
    toString() { return `matrix(${this._m().join(', ')})`; }
    toFloat64Array() { const { a, b, c, d, e, f } = this; return f64([a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1]); }
  }
  class DOMMatrix extends DOMMatrixReadOnly {
    _set(m) { [this.a, this.b, this.c, this.d, this.e, this.f] = m; return this; }
    multiplySelf(o) { return this._set(times(this._m(), matrixOf(o))); } translateSelf(x, y) { return this._set(this.translate(x, y)._m()); } scaleSelf(x, y) { return this._set(this.scale(x, y)._m()); } rotateSelf(d) { return this._set(this.rotate(d)._m()); } invertSelf() { return this._set(this.inverse()._m()); }
  }
  const matrixOf = (o) => o ? [o.a ?? o.m11 ?? 1, o.b ?? o.m12 ?? 0, o.c ?? o.m21 ?? 0, o.d ?? o.m22 ?? 1, o.e ?? o.m41 ?? 0, o.f ?? o.m42 ?? 0] : [1, 0, 0, 1, 0, 0];
  const times = (m, n) => [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]];
  const mapped = (m, x, y) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
  const inverted = (m) => { const det = m[0] * m[3] - m[1] * m[2]; return det ? [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det, (m[2] * m[5] - m[3] * m[4]) / det, (m[1] * m[4] - m[0] * m[5]) / det] : null; };
  const POINTS = [2, 2, 4, 6, 0];
  const transformSegments = (list, m) => { const out = []; for (let i = 0; i < list.length;) { const kind = list[i++]; out.push(kind); for (let k = 0; k < POINTS[kind]; k += 2) out.push(...mapped(m, list[i + k], list[i + k + 1])); i += POINTS[kind]; } return out; };
  const finite = (...n) => n.every(Number.isFinite);
  // Path building, shared by contexts and Path2D. Points are stored under the transform in force.
  class PathSink {
    constructor() { define(this, '_s', []); define(this, '_at', null); define(this, '_start', null); }
    get _t() { return null; }
    _point(x, y) { return this._t ? mapped(this._t, x, y) : [x, y]; }
    moveTo(x, y) { x = +x; y = +y; if (!finite(x, y)) return; this._s.push(0, ...this._point(x, y)); this._at = this._start = [x, y]; }
    _need(x, y) { if (!this._at) this.moveTo(x, y); }
    lineTo(x, y) { x = +x; y = +y; if (!finite(x, y)) return; if (!this._at) { this.moveTo(x, y); return; } this._s.push(1, ...this._point(x, y)); this._at = [x, y]; }
    quadraticCurveTo(a, b, x, y) { if (!finite(+a, +b, +x, +y)) return; this._need(a, b); this._s.push(2, ...this._point(+a, +b), ...this._point(+x, +y)); this._at = [+x, +y]; }
    bezierCurveTo(a, b, c, d, x, y) { if (!finite(+a, +b, +c, +d, +x, +y)) return; this._need(a, b); this._s.push(3, ...this._point(+a, +b), ...this._point(+c, +d), ...this._point(+x, +y)); this._at = [+x, +y]; }
    closePath() { if (this._at) { this._s.push(4); this._at = this._start; } }
    rect(x, y, w, h) { x = +x; y = +y; w = +w; h = +h; if (!finite(x, y, w, h)) return; this.moveTo(x, y); this.lineTo(x + w, y); this.lineTo(x + w, y + h); this.lineTo(x, y + h); this.closePath(); this.moveTo(x, y); }
    roundRect(x, y, w, h, radii = 0) {
      x = +x; y = +y; w = +w; h = +h; if (!finite(x, y, w, h)) return;
      let list = (Array.isArray(radii) ? radii : [radii]).map((v) => typeof v === 'object' ? [+v.x || 0, +v.y || 0] : [+v, +v]);
      if (!list.length || list.length > 4) throw new RangeError('radii takes one to four numbers');
      if (list.flat().some((v) => v < 0)) throw new RangeError('a radius is negative');
      let [tl, tr = tl, br = tl, bl = tr] = list;
      if (w < 0) { x += w; w = -w; [tl, tr, br, bl] = [tr, tl, bl, br]; } if (h < 0) { y += h; h = -h; [tl, tr, br, bl] = [bl, br, tr, tl]; }
      const k = Math.min(1, w / (tl[0] + tr[0] || 1e-9), w / (bl[0] + br[0] || 1e-9), h / (tl[1] + bl[1] || 1e-9), h / (tr[1] + br[1] || 1e-9));
      [tl, tr, br, bl] = [tl, tr, br, bl].map((r) => [r[0] * k, r[1] * k]);
      this.moveTo(x + tl[0], y); this.lineTo(x + w - tr[0], y); this._corner(x + w - tr[0], y + tr[1], tr, -Math.PI / 2); this.lineTo(x + w, y + h - br[1]); this._corner(x + w - br[0], y + h - br[1], br, 0);
      this.lineTo(x + bl[0], y + h); this._corner(x + bl[0], y + h - bl[1], bl, Math.PI / 2); this.lineTo(x, y + tl[1]); this._corner(x + tl[0], y + tl[1], tl, Math.PI); this.closePath(); this.moveTo(x, y);
    }
    _corner(cx, cy, r, from) { if (r[0] > 0 && r[1] > 0) this.ellipse(cx, cy, r[0], r[1], 0, from, from + Math.PI / 2); }
    arc(x, y, r, from, to, back = false) { this.ellipse(x, y, r, r, 0, from, to, back); }
    ellipse(cx, cy, rx, ry, rotation, from, to, back = false) {
      [cx, cy, rx, ry, rotation, from, to] = [cx, cy, rx, ry, rotation, from, to].map(Number);
      if (!finite(cx, cy, rx, ry, rotation, from, to)) return;
      if (rx < 0 || ry < 0) throw new DOMException('The radius is negative.', 'IndexSizeError');
      const turn = 2 * Math.PI; let sweep = to - from;
      if (!back) sweep = sweep >= turn ? turn : ((sweep % turn) + turn) % turn; else sweep = -sweep >= turn ? -turn : -(((-sweep % turn) + turn) % turn);
      if (back && to - from === 0) sweep = 0;
      const cos = Math.cos(rotation), sin = Math.sin(rotation), at = (t, dx = 0, dy = 0) => { const px = rx * Math.cos(t) + dx * rx, py = ry * Math.sin(t) + dy * ry; return [cx + px * cos - py * sin, cy + px * sin + py * cos]; };
      this.lineTo(...at(from)); if (!this._at) this.moveTo(...at(from));
      const count = Math.max(1, Math.ceil(Math.abs(sweep) / (Math.PI / 2) - 1e-9)), step = sweep / count, k = 4 / 3 * Math.tan(step / 4);
      if (sweep) for (let i = 0; i < count; i++) { const a = from + i * step, b = a + step; this.bezierCurveTo(...at(a, -Math.sin(a) * k, Math.cos(a) * k), ...at(b, Math.sin(b) * k, -Math.cos(b) * k), ...at(b)); }
    }
    arcTo(x1, y1, x2, y2, r) {
      [x1, y1, x2, y2, r] = [x1, y1, x2, y2, r].map(Number); if (!finite(x1, y1, x2, y2, r)) return;
      if (r < 0) throw new DOMException('The radius is negative.', 'IndexSizeError');
      this._need(x1, y1); const [x0, y0] = this._at;
      const ax = x0 - x1, ay = y0 - y1, bx = x2 - x1, by = y2 - y1, la = Math.hypot(ax, ay), lb = Math.hypot(bx, by), cross = ax * by - ay * bx;
      if (!la || !lb || !cross || !r) { this.lineTo(x1, y1); return; }
      const half = Math.acos(Math.max(-1, Math.min(1, (ax * bx + ay * by) / (la * lb)))) / 2, d = r / Math.tan(half);
      const tx = x1 + ax / la * d, ty = y1 + ay / la * d, ux = x1 + bx / lb * d, uy = y1 + by / lb * d;
      const sign = cross > 0 ? -1 : 1, cx = tx + sign * -ay / la * r * -1, cy = ty + sign * ax / la * r * -1;
      this.lineTo(tx, ty); this.arc(cx, cy, r, Math.atan2(ty - cy, tx - cx), Math.atan2(uy - cy, ux - cx), cross > 0);
    }
  }
  class Path2D extends PathSink {
    constructor(from) { super(); if (from instanceof Path2D) this._s.push(...from._s); else if (from !== undefined) this._s.push(...native.svgPath(String(from))); if (this._s.length) this._at = this._start = [0, 0]; }
    addPath(path, matrix) { this._s.push(...transformSegments(path._s, matrixOf(matrix))); if (this._s.length) this._at = this._start = [0, 0]; }
  }
  const colors = new Map();
  const parseColor = (text) => { text = String(text); if (!colors.has(text)) { if (colors.size > 2000) colors.clear(); colors.set(text, native.color(text.trim())); } return colors.get(text); };
  const showColor = ([r, g, b, a]) => { const n = [r, g, b].map((v) => Math.round(v * 255)); return a >= 1 ? '#' + n.map((v) => v.toString(16).padStart(2, '0')).join('') : `rgba(${n.join(', ')}, ${Math.round(+a.toFixed(2) * 255) === Math.round(a * 255) ? +a.toFixed(2) : +a.toFixed(3)})`; };
  class CanvasGradient {
    constructor(kind, numbers) { define(this, '_k', kind); define(this, '_n', numbers); define(this, '_stops', []); }
    addColorStop(offset, color) {
      offset = +offset; if (!(offset >= 0 && offset <= 1)) throw new DOMException('The offset is outside 0 to 1.', 'IndexSizeError');
      const c = parseColor(color); if (!c) throw new DOMException(`'${color}' is not a color.`, 'SyntaxError');
      let at = this._stops.length; while (at > 0 && this._stops[at - 1][0] > offset) at--; this._stops.splice(at, 0, [offset, ...c]);
    }
  }
  class CanvasPattern { constructor(source, repeat, clean) { define(this, '_src', source); define(this, '_r', repeat); define(this, '_clean', clean); define(this, '_m', [1, 0, 0, 1, 0, 0]); } setTransform(m) { this._m = matrixOf(m); } }
  class ImageData {
    constructor(a, b, c) {
      const data = a instanceof Uint8ClampedArray ? a : null, width = data ? b : a, height = data ? c ?? data.length / 4 / b : b;
      if (!(width > 0 && height > 0)) throw new DOMException('The size is zero.', 'IndexSizeError');
      if (data && data.length !== width * height * 4) throw new DOMException('The size does not fit the data.', 'InvalidStateError');
      for (const [name, value] of [['width', width >>> 0], ['height', height >>> 0], ['data', data || new Uint8ClampedArray((width >>> 0) * (height >>> 0) * 4)], ['colorSpace', 'srgb']]) Object.defineProperty(this, name, { value, enumerable: true });
    }
  }
  class TextMetrics { }
  // What can be drawn: the node its pixels are under, its size, and whether scripts may read it.
  const pictureOf = (source) => {
    if (source instanceof OffscreenCanvas || source instanceof ImageBitmap) source = source._node;
    if (source instanceof Canvas) { if (!source.width || !source.height) throw new DOMException('The canvas is empty.', 'InvalidStateError'); if (!prop(source).context) native.canvasRead(source[ID], 0, 0, 1, 1); showWebgl(source); return { id: source[ID], width: source.width, height: source.height, clean: !prop(source).tainted }; }
    if (source instanceof Img) { if (!source.complete) return null; const size = native.imageSize(source[ID]); if (!size) { if (prop(source).failed) throw new DOMException('The image is broken.', 'InvalidStateError'); return null; } return { id: source[ID], width: size[0], height: size[1], clean: isClean(source) }; }
    throw new TypeError('This cannot be drawn.');
  };
  // The pixels of something in the page, for textures.
  const pixelsOf = (source) => {
    if (source instanceof ImageData) return { width: source.width, height: source.height, data: source.data, clean: true };
    const picture = pictureOf(source); if (!picture) return null; const bytes = native.pictureRead(picture.id); if (!bytes) return null;
    const size = new DataView(bytes.buffer, bytes.byteOffset, 8); return { width: size.getUint32(0, true), height: size.getUint32(4, true), data: bytes.subarray(8), clean: picture.clean };
  };
  const evaluate = global.eval, contexts = new Set(); let webglLibrary = null;
  const webgl = () => webglLibrary || (webglLibrary = evaluate(native.library('webgl'))(evaluate(native.library('glsl'))(), { Event, DOMException, pixelsOf, warn: (text) => native.log(text), later: (f) => addTimer(f, 0, false, []) }));
  const showWebgl = (canvas) => { const core = prop(canvas).webgl; if (!core || !core.dirty) return; native.canvasWrite(canvas[ID], core.present(), core.screen.w, f64([0, 0, 0, 0, core.screen.w, core.screen.h])); };
  const showAll = () => { let any = false; for (const ref of contexts) { const canvas = ref.deref(); if (!canvas) { contexts.delete(ref); continue; } const core = prop(canvas).webgl; if (core && core.dirty) { showWebgl(canvas); core.dirty = false; core.afterPresent(); any = true; } } return any; };
  // The element at a point of the viewport, as seen from a tree.
  const pointed = (x, y, root) => {
    const [w, h] = native.viewport(); if (!(x >= 0 && y >= 0 && x < w && y < h)) return null;
    const id = native.elementAt(+x, +y); let n = id === null || id === undefined ? null : wrap(id); if (n && n.nodeType !== 1) n = n.parentElement || (n.parentNode instanceof ShadowRoot ? n.parentNode.host : null);
    if (!n) return root === document ? document.documentElement : null;
    for (let top = n.getRootNode(); top !== root && top instanceof ShadowRoot; top = n.getRootNode()) n = top.host;
    return n;
  };
  const isClean = (img) => { const p = prop(img); if (p.clean !== undefined) return p.clean; try { const url = new URL(img.src); return /^(data|blob):$/.test(url.protocol) || url.origin === location.origin && url.origin !== 'null'; } catch (_) { return false; } };
  const DEFAULTS = () => ({ t: [1, 0, 0, 1, 0, 0], clip: 0, fill: '#000000', stroke: '#000000', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter', miterLimit: 10, dash: [], dashOffset: 0, font: '10px sans-serif', align: 'start', baseline: 'alphabetic', direction: 'inherit', letterSpacing: '0px', wordSpacing: '0px', fontKerning: 'auto', alpha: 1, op: 'source-over', shadowColor: 'rgba(0, 0, 0, 0)', shadowBlur: 0, shadowX: 0, shadowY: 0, smooth: true, quality: 'low', filter: 'none' });
  const OPERATIONS = 'source-over source-in source-out source-atop destination-over destination-in destination-out destination-atop lighter copy xor multiply screen overlay darken lighten color-dodge color-burn hard-light soft-light difference exclusion'.split(' ');
  class CanvasRenderingContext2D extends PathSink {
    constructor(canvas, attributes) { super(); define(this, '_c', canvas); define(this, '_g', DEFAULTS()); define(this, '_stack', []); define(this, '_a', attributes || {}); }
    get canvas() { return prop(this._c).offscreen || this._c; }
    get _t() { return this._g.t; }
    getContextAttributes() { return { alpha: true, colorSpace: 'srgb', desynchronized: false, willReadFrequently: !!this._a.willReadFrequently }; }
    isContextLost() { return false; }
    reset() { native.canvasReset(this._c[ID]); this._g = DEFAULTS(); this._stack.length = 0; this.beginPath(); prop(this._c).tainted = false; }
    save() { this._stack.push({ ...this._g, t: this._g.t.slice(), dash: this._g.dash.slice() }); }
    restore() { const g = this._stack.pop(); if (g) { const before = this._g.t; this._g = g; this._rebase(before); } }
    // The current point is kept in the coordinates in force.
    _rebase(before) { const back = inverted(this._g.t); for (const key of ['_at', '_start']) if (this[key] && back) this[key] = mapped(back, ...mapped(before, ...this[key])); }
    _transform(t) { if (!finite(...t)) return; const before = this._g.t; this._g.t = t; this._rebase(before); }
    scale(x, y) { this._transform(times(this._g.t, [+x, 0, 0, +y, 0, 0])); } rotate(a) { this._transform(times(this._g.t, [Math.cos(a), Math.sin(a), -Math.sin(a), Math.cos(a), 0, 0])); } translate(x, y) { this._transform(times(this._g.t, [1, 0, 0, 1, +x, +y])); }
    transform(a, b, c, d, e, f) { this._transform(times(this._g.t, [a, b, c, d, e, f].map(Number))); }
    setTransform(a, b, c, d, e, f) { this._transform(a === undefined || typeof a === 'object' ? matrixOf(a) : [a, b, c, d, e, f].map(Number)); }
    resetTransform() { this._transform([1, 0, 0, 1, 0, 0]); } getTransform() { return new DOMMatrix(this._g.t); }
    _style(name, value) {
      if (value instanceof CanvasGradient || value instanceof CanvasPattern) { this._g[name] = value; return; }
      const c = parseColor(value); if (c) this._g[name] = showColor(c);
    }
    get fillStyle() { return this._g.fill; } set fillStyle(v) { this._style('fill', v); }
    get strokeStyle() { return this._g.stroke; } set strokeStyle(v) { this._style('stroke', v); }
    get shadowColor() { return this._g.shadowColor; } set shadowColor(v) { const c = parseColor(v); if (c) this._g.shadowColor = showColor(c); }
    get globalCompositeOperation() { return this._g.op; } set globalCompositeOperation(v) { if (OPERATIONS.includes(v)) this._g.op = v; }
    get font() { return this._g.font; } set font(v) { v = String(v).trim(); if (/(^|\s)(\d*\.?\d+(px|pt|em|rem|%|pc|cm|mm|in|vw|vh)|(x+-)?(small|large)|medium|smaller|larger)(\/\S+)?\s+\S/i.test(v)) this._g.font = v; }
    setLineDash(list) { list = [...list].map(Number); if (list.some((v) => !(v >= 0 && Number.isFinite(v)))) return; this._g.dash = list.length % 2 ? [...list, ...list] : list; }
    getLineDash() { return this._g.dash.slice(); }
    _paint(style, alpha = 1) {
      if (style instanceof CanvasGradient) return [f64([style._k, ...this._g.t, ...style._n, ...style._stops.flat()]), null, style._stops.length > 0];
      if (style instanceof CanvasPattern) { if (!style._clean) prop(this._c).tainted = true; return [f64([4, ...times(this._g.t, style._m), /^(repeat|repeat-x)$/.test(style._r) ? 1 : 0, /^(repeat|repeat-y)$/.test(style._r) ? 1 : 0]), style._src, true]; }
      return [f64([0, ...parseColor(style)]), null, true];
    }
    _state() { const g = this._g; return f64([g.alpha, g.clip, ...parseColor(g.shadowColor), g.shadowBlur, g.shadowX, g.shadowY, g.smooth ? 1 : 0]); }
    _fill(path, even, style) { const [paint, source, any] = this._paint(style); if (any) native.canvasFill(this._c[ID], f64(path), even ? 1 : 0, paint, this._state(), this._g.op, source); }
    _pen() { const g = this._g; return f64([...g.t, g.lineWidth, { butt: 0, round: 1, square: 2 }[g.lineCap], { miter: 0, round: 1, bevel: 2 }[g.lineJoin], g.miterLimit, g.dashOffset, ...g.dash]); }
    _stroke(path) { const [paint, source, any] = this._paint(this._g.stroke); if (any) native.canvasStroke(this._c[ID], f64(path), this._pen(), paint, this._state(), this._g.op, source); }
    beginPath() { this._s.length = 0; this._at = this._start = null; }
    _args(a, b) { return a instanceof Path2D ? [transformSegments(a._s, this._g.t), b === 'evenodd'] : [this._s, a === 'evenodd']; }
    fill(a, b) { const [path, even] = this._args(a, b); this._fill(path, even, this._g.fill); }
    stroke(path) { this._stroke(path instanceof Path2D ? transformSegments(path._s, this._g.t) : this._s); }
    clip(a, b) { const [path, even] = this._args(a, b); this._g.clip = native.canvasClip(this._c[ID], f64(path), even ? 1 : 0, this._g.clip) ?? 0; }
    isPointInPath(a, x, y, rule) { let path = this._s; if (a instanceof Path2D) path = transformSegments(a._s, this._g.t); else [x, y, rule] = [a, x, y]; return !!native.canvasHit(f64(path), rule === 'evenodd' ? 1 : 0, f64([x, y]), f64([])); }
    isPointInStroke(a, x, y) { let path = this._s; if (a instanceof Path2D) path = transformSegments(a._s, this._g.t); else [x, y] = [a, x]; return !!native.canvasHit(f64(path), 0, f64([x, y]), this._pen()); }
    _box(x, y, w, h) { const p = new Path2D(); p.rect(x, y, w, h); return transformSegments(p._s, this._g.t); }
    fillRect(x, y, w, h) { if (finite(+x, +y, +w, +h) && +w && +h) this._fill(this._box(x, y, w, h), false, this._g.fill); }
    strokeRect(x, y, w, h) { if (finite(+x, +y, +w, +h) && (+w || +h)) this._stroke(this._box(x, y, w, h)); }
    clearRect(x, y, w, h) { if (finite(+x, +y, +w, +h) && +w && +h) native.canvasClear(this._c[ID], f64(this._box(x, y, w, h)), this._g.clip); }
    createLinearGradient(...n) { return new CanvasGradient(1, n.map(Number)); }
    createRadialGradient(...n) { n = n.map(Number); if (n[2] < 0 || n[5] < 0) throw new DOMException('A radius is negative.', 'IndexSizeError'); return new CanvasGradient(2, n); }
    createConicGradient(...n) { return new CanvasGradient(3, n.map(Number)); }
    createPattern(source, repeat) { repeat = repeat || 'repeat'; if (!/^(repeat|repeat-x|repeat-y|no-repeat)$/.test(repeat)) throw new DOMException(`'${repeat}' is not a repetition.`, 'SyntaxError'); const picture = pictureOf(source); return picture && new CanvasPattern(picture.id, repeat, picture.clean); }
    drawImage(source, ...n) {
      if (![2, 4, 8].includes(n.length)) throw new TypeError('drawImage takes 3, 5 or 9 arguments');
      const picture = pictureOf(source); if (!picture) return; n = n.map(Number); if (!finite(...n)) return;
      let [sx, sy, sw, sh, dx, dy, dw, dh] = n.length === 8 ? n : [0, 0, picture.width, picture.height, n[0], n[1], n[2] ?? picture.width, n[3] ?? picture.height];
      if (sw < 0) { sx += sw; sw = -sw; } if (sh < 0) { sy += sh; sh = -sh; }
      if (!sw || !sh || !dw || !dh) return;
      // Only what the picture has is drawn.
      const x0 = Math.max(sx, 0), y0 = Math.max(sy, 0), x1 = Math.min(sx + sw, picture.width), y1 = Math.min(sy + sh, picture.height);
      if (x1 <= x0 || y1 <= y0) return; const kx = dw / sw, ky = dh / sh;
      if (!picture.clean) prop(this._c).tainted = true;
      native.canvasPicture(this._c[ID], picture.id, f64([x0, y0, x1 - x0, y1 - y0, dx + (x0 - sx) * kx, dy + (y0 - sy) * ky, (x1 - x0) * kx, (y1 - y0) * ky, ...this._g.t]), this._state(), this._g.op);
    }
    _css() { const g = this._g; return `font: ${g.font}; letter-spacing: ${g.letterSpacing}; word-spacing: ${g.wordSpacing}`; }
    measureText(text) {
      const [width, ascent, descent, x0, y0, x1, y1] = native.textMeasure(this._css(), String(text).replace(/[\t\n\f\r]/g, ' ')), [dx, dy] = this._anchor(width, ascent, descent);
      return Object.assign(new TextMetrics(), { width, actualBoundingBoxLeft: -x0 - dx, actualBoundingBoxRight: x1 + dx, actualBoundingBoxAscent: -y0 - dy, actualBoundingBoxDescent: y1 + dy, fontBoundingBoxAscent: ascent - dy, fontBoundingBoxDescent: descent + dy, emHeightAscent: ascent, emHeightDescent: descent, alphabeticBaseline: -dy, hangingBaseline: ascent * 0.8 - dy, ideographicBaseline: -descent - dy });
    }
    _anchor(width, ascent, descent) { const { align, baseline } = this._g; return [{ center: -width / 2, right: -width, end: -width }[align] || 0, { top: ascent, hanging: ascent * 0.8, middle: (ascent - descent) / 2, ideographic: -descent, bottom: -descent }[baseline] || 0]; }
    _text(text, x, y, limit, draw) {
      x = +x; y = +y; if (!finite(x, y) || limit !== undefined && !(+limit > 0)) return; text = String(text).replace(/[\t\n\f\r]/g, ' ');
      const [width, ascent, descent] = native.textMeasure(this._css(), text), squeeze = limit !== undefined && width > limit ? limit / width : 1, [dx, dy] = this._anchor(width * squeeze, ascent, descent);
      draw(transformSegments(native.textPath(this._css(), text), times(this._g.t, [squeeze, 0, 0, 1, x + dx, y + dy])));
    }
    fillText(text, x, y, limit) { this._text(text, x, y, limit, (path) => this._fill(path, false, this._g.fill)); }
    strokeText(text, x, y, limit) { this._text(text, x, y, limit, (path) => this._stroke(path)); }
    createImageData(a, b) { return a instanceof ImageData ? new ImageData(a.width, a.height) : new ImageData(Math.abs(a), Math.abs(b)); }
    getImageData(x, y, w, h) {
      if (prop(this._c).tainted) throw new DOMException('The canvas has been tainted by cross-origin data.', 'SecurityError');
      x |= 0; y |= 0; w |= 0; h |= 0; if (!w || !h) throw new DOMException('The size is zero.', 'IndexSizeError');
      if (w < 0) { x += w; w = -w; } if (h < 0) { y += h; h = -h; }
      const bytes = native.canvasRead(this._c[ID], x, y, w, h); if (!bytes) throw new RangeError('Out of memory');
      return new ImageData(new Uint8ClampedArray(bytes.buffer, bytes.byteOffset, bytes.length), w, h);
    }
    putImageData(image, x, y, dx = 0, dy = 0, dw = image.width, dh = image.height) {
      if (dw < 0) { dx += dw; dw = -dw; } if (dh < 0) { dy += dh; dh = -dh; }
      const left = Math.max(dx, 0), top = Math.max(dy, 0); native.canvasWrite(this._c[ID], new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength), image.width, f64([x | 0, y | 0, left, top, Math.max(left, Math.min(dx + dw, image.width)), Math.max(top, Math.min(dy + dh, image.height))]));
    }
    drawFocusIfNeeded() { } scrollPathIntoView() { }
  }
  const contextProperty = (name, key, accept) => Object.defineProperty(CanvasRenderingContext2D.prototype, name, { configurable: true, enumerable: true, get() { return this._g[key]; }, set(v) { v = accept(v, this._g[key]); this._g[key] = v; } });
  const positive = (v, old) => Number.isFinite(+v) && +v > 0 ? +v : old, number = (v, old) => Number.isFinite(+v) ? +v : old, oneOf = (...names) => (v, old) => names.includes(v) ? v : old;
  contextProperty('lineWidth', 'lineWidth', positive); contextProperty('miterLimit', 'miterLimit', positive); contextProperty('lineDashOffset', 'dashOffset', number); contextProperty('shadowOffsetX', 'shadowX', number); contextProperty('shadowOffsetY', 'shadowY', number);
  contextProperty('shadowBlur', 'shadowBlur', (v, old) => Number.isFinite(+v) && +v >= 0 ? +v : old); contextProperty('globalAlpha', 'alpha', (v, old) => +v >= 0 && +v <= 1 ? +v : old);
  contextProperty('lineCap', 'lineCap', oneOf('butt', 'round', 'square')); contextProperty('lineJoin', 'lineJoin', oneOf('miter', 'round', 'bevel')); contextProperty('textAlign', 'align', oneOf('start', 'end', 'left', 'right', 'center')); contextProperty('textBaseline', 'baseline', oneOf('top', 'hanging', 'middle', 'alphabetic', 'ideographic', 'bottom'));
  contextProperty('direction', 'direction', oneOf('ltr', 'rtl', 'inherit')); contextProperty('imageSmoothingEnabled', 'smooth', Boolean); contextProperty('imageSmoothingQuality', 'quality', oneOf('low', 'medium', 'high')); contextProperty('fontKerning', 'fontKerning', oneOf('auto', 'normal', 'none')); contextProperty('filter', 'filter', oneOf('none'));
  for (const key of ['letterSpacing', 'wordSpacing']) contextProperty(key, key, (v, old) => /^-?\d*\.?\d+(px|em|rem)$/.test(v) ? v : old);

  const Canvas = element('HTMLCanvasElement', 'canvas');
  for (const [name, fallback] of [['width', 300], ['height', 150]]) Object.defineProperty(Canvas.prototype, name, { configurable: true, enumerable: true, get() { const v = parseInt(this.getAttribute(name), 10); return v >= 0 ? v : fallback; }, set(v) { v = v >>> 0; this.setAttribute(name, v > 0x7fffffff ? fallback : v); } });
  const pngOf = (canvas) => { if (prop(canvas).tainted) throw new DOMException('The canvas has been tainted by cross-origin data.', 'SecurityError'); return canvas.width && canvas.height ? (showWebgl(canvas), native.canvasPng(canvas[ID])) : null; };
  const latin1 = (bytes) => { let out = ''; for (let i = 0; i < bytes.length; i += 8192) out += String.fromCharCode(...bytes.subarray(i, i + 8192)); return out; };
  Object.assign(Canvas.prototype, {
    getContext(kind, attributes) {
      const p = prop(this); if (kind === 'experimental-webgl') kind = 'webgl'; if (p.context) return p.kind === kind ? p.context : null;
      if (kind === '2d') p.context = new CanvasRenderingContext2D(this, attributes);
      else if (kind === 'webgl' || kind === 'webgl2') { const made = webgl().create(this, p.offscreen || this, attributes, kind === 'webgl2'); if (!made) return null; p.context = made.context; p.webgl = made.core; contexts.add(new WeakRef(this)); native.canvasRead(this[ID], 0, 0, 1, 1); }
      else return null;
      p.kind = kind; return p.context;
    },
    toDataURL() { const png = pngOf(this); return png ? 'data:image/png;base64,' + btoa(latin1(png)) : 'data:,'; },
    toBlob(callback) { const png = pngOf(this); addTimer(() => callback(png ? new Blob([png], { type: 'image/png' }) : null), 0, false, []); },
    captureStream() { throw new DOMException('Streams are not supported.', 'NotSupportedError'); }, transferControlToOffscreen() { throw new DOMException('Workers are not supported.', 'NotSupportedError'); },
  });
  class OffscreenCanvas extends EventTarget {
    constructor(width, height) { super(); define(this, '_node', document.createElement('canvas')); prop(this._node).offscreen = this; this.width = width; this.height = height; }
    get width() { return this._node.width; } set width(v) { this._node.width = v; } get height() { return this._node.height; } set height(v) { this._node.height = v; }
    getContext(kind, attributes) { return this._node.getContext(kind, attributes); }
    convertToBlob() { try { const png = pngOf(this._node); return Promise.resolve(new Blob([png], { type: 'image/png' })); } catch (e) { return Promise.reject(e); } }
    transferToImageBitmap() { const copy = bitmapOf(this._node, 0, 0, this.width, this.height); this._node.width = this.width; return copy; }
  }
  class ImageBitmap { get width() { return this._node ? this._node.width : 0; } get height() { return this._node ? this._node.height : 0; } close() { if (this._node) native.canvasReset(this._node[ID]); this._node = null; } }
  const bitmapOf = (source, x, y, w, h) => {
    const node = document.createElement('canvas'); node.width = Math.abs(w); node.height = Math.abs(h); const context = node.getContext('2d');
    context.imageSmoothingEnabled = false; context.drawImage(source, x, y, w, h, 0, 0, Math.abs(w), Math.abs(h));
    const bitmap = new ImageBitmap(); define(bitmap, '_node', node); return bitmap;
  };
  const createImageBitmap = async (source, ...box) => {
    if (source instanceof Blob) { const img = document.createElement('img'); if (!native.setPicture(img[ID], source._b)) throw new DOMException('The image could not be decoded.', 'InvalidStateError'); const p = prop(img); p.loaded = p.clean = true; p.src = 'blob:'; img.setAttribute('src', 'blob:'); source = img; }
    if (source instanceof ImageData) { const node = document.createElement('canvas'); node.width = source.width; node.height = source.height; node.getContext('2d').putImageData(source, 0, 0); source = node; }
    const picture = pictureOf(source); if (!picture) throw new DOMException('The image is not ready.', 'InvalidStateError');
    const [x = 0, y = 0, w = picture.width, h = picture.height] = box.filter((v) => typeof v === 'number');
    if (!w || !h) throw new RangeError('The size is zero.'); return bitmapOf(source, x, y, w, h);
  };

  const formOf = { get() { const id = this.getAttribute('form'); return id ? document.getElementById(id) : this.closest('form'); } };
  const labelsOf = { get() { const l = this.id ? [...document.querySelectorAll(`label[for="${CSS.escape(this.id)}"]`)] : []; const p = this.closest('label'); if (p) l.push(p); return l; } };
  const valid = { validity: { get() { return { valid: !(this.required && !this.value), valueMissing: !!(this.required && !this.value) }; } }, validationMessage: { get() { return ''; } }, willValidate: { get() { return true; } }, form: formOf, labels: labelsOf };
  const validation = { checkValidity() { return this.validity.valid; }, reportValidity() { return this.validity.valid; }, setCustomValidity() { } };
  const Input = element('HTMLInputElement', 'input', 'name placeholder autocomplete pattern min max step accept alt', 'disabled required readOnly multiple', 'maxLength minLength size');
  reflect(Input, { defaultValue: 'value' }, { defaultChecked: 'checked' });
  Object.defineProperties(Input.prototype, {
    type: { configurable: true, enumerable: true, get() { return (this.getAttribute('type') || 'text').toLowerCase(); }, set(v) { this.setAttribute('type', v); } },
    value: {
      configurable: true, enumerable: true,
      get() { if (this.type === 'file') { const f = this.files[0]; return f ? 'C:\\fakepath\\' + f.name : ''; } if (/^(checkbox|radio)$/.test(this.type)) return this.getAttribute('value') ?? 'on'; if (/^(hidden|submit|button|reset|image)$/.test(this.type)) return this.getAttribute('value') ?? ''; return native.value(this[ID]); },
      set(v) { v = v === null || v === undefined ? '' : String(v); if (this.type === 'file') { if (v === '') { prop(this).files = new FileList([]); native.setValue(this[ID], ''); } return; } if (/^(checkbox|radio|hidden|submit|button|reset|image)$/.test(this.type)) this.setAttribute('value', v); else native.setValue(this[ID], v); },
    },
    checked: {
      configurable: true, enumerable: true, get() { const p = prop(this); return p.checked === undefined ? this.hasAttribute('checked') : p.checked; },
      set(v) { prop(this).checked = !!v; if (!/^(checkbox|radio)$/.test(this.type)) return; native.setValue(this[ID], v ? '1' : '0'); if (v && this.type === 'radio' && this.name) for (const o of (this.form || document).querySelectorAll(`input[type=radio][name="${CSS.escape(this.name)}"]`)) if (o !== this && o.form === this.form) { prop(o).checked = false; native.setValue(o[ID], '0'); } },
    },
    indeterminate: { configurable: true, enumerable: true, get() { return !!prop(this).indeterminate; }, set(v) { prop(this).indeterminate = !!v; } },
    valueAsNumber: { get() { return parseFloat(this.value); }, set(v) { this.value = String(v); } },
    files: { configurable: true, enumerable: true, get() { return this.type === 'file' ? prop(this).files || (prop(this).files = new FileList([])) : null; }, set(v) { if (this.type === 'file' && v instanceof FileList) { prop(this).files = v; native.setValue(this[ID], fileNames(v)); } } },
    webkitdirectory: { configurable: true, enumerable: true, get() { return this.hasAttribute('webkitdirectory'); }, set(v) { this.toggleAttribute('webkitdirectory', !!v); } },
    ...valid,
  });
  const selection = {
    get selectionStart() { return native.selection(this[ID])[0]; }, set selectionStart(v) { this.setSelectionRange(v, Math.max(v, this.selectionEnd)); },
    get selectionEnd() { return native.selection(this[ID])[1]; }, set selectionEnd(v) { this.setSelectionRange(Math.min(v, this.selectionStart), v); },
    get selectionDirection() { const [, , back] = native.selection(this[ID]); return back ? 'backward' : 'none'; }, set selectionDirection(d) { this.setSelectionRange(this.selectionStart, this.selectionEnd, d); },
    setSelectionRange(a, b, direction) { const n = this.value.length, e = Math.min(Math.max(b >>> 0, 0), n), s = Math.min(a >>> 0, e); if (direction === 'backward') native.select(this[ID], e, s); else native.select(this[ID], s, e); },
    select() { this.setSelectionRange(0, this.value.length); this.dispatchEvent(new Event('select', { bubbles: true })); },
    setRangeText(text, start = this.selectionStart, end = this.selectionEnd, mode = 'preserve') {
      const v = this.value, s = this.selectionStart, e = this.selectionEnd, grown = String(text).length - (end - start); this.value = v.slice(0, start) + text + v.slice(end);
      if (mode === 'select') this.setSelectionRange(start, start + text.length); else if (mode === 'start') this.setSelectionRange(start, start); else if (mode === 'end') this.setSelectionRange(start + text.length, start + text.length); else this.setSelectionRange(s > end ? s + grown : Math.min(s, start + text.length), e > end ? e + grown : Math.min(e, start + text.length));
    },
  };
  mix(Input.prototype, validation, selection); Input.prototype.showPicker = function () { if (!native.isActive()) throw new DOMException('showPicker() needs a click.', 'NotAllowedError'); pick(this); }; Input.prototype.stepUp = function () { };
  const TextArea = element('HTMLTextAreaElement', 'textarea', 'name placeholder autocomplete wrap', 'disabled required readOnly', 'rows cols maxLength minLength');
  Object.defineProperties(TextArea.prototype, {
    type: { get() { return 'textarea'; } },
    value: { configurable: true, enumerable: true, get() { const p = prop(this); return p.dirty ? native.value(this[ID]) : this.textContent; }, set(v) { prop(this).dirty = true; native.setValue(this[ID], v === null || v === undefined ? '' : String(v)); } },
    defaultValue: { configurable: true, enumerable: true, get() { return this.textContent; }, set(v) { this.textContent = v; } }, textLength: { get() { return this.value.length; } }, ...valid,
  });
  mix(TextArea.prototype, validation, selection);
  const Button = element('HTMLButtonElement', 'button', 'name value formAction formMethod', 'disabled');
  Object.defineProperties(Button.prototype, { type: { get() { const t = (this.getAttribute('type') || '').toLowerCase(); return /^(button|reset)$/.test(t) ? t : 'submit'; }, set(v) { this.setAttribute('type', v); } }, ...valid });
  mix(Button.prototype, validation);
  // What a menu shows is drawn from outside, by the number of the option.
  const showSelect = (select) => { if (select && !select.multiple) native.setValue(select[ID], String(select.selectedIndex)); };
  const Option = element('HTMLOptionElement', 'option', '', 'disabled');
  Object.defineProperties(Option.prototype, {
    value: { configurable: true, enumerable: true, get() { return this.getAttribute('value') ?? this.text; }, set(v) { this.setAttribute('value', v); } },
    text: { get() { return this.textContent.trim().replace(/\s+/g, ' '); }, set(v) { this.textContent = v; } }, label: { get() { return this.getAttribute('label') ?? this.text; } },
    defaultSelected: { get() { return this.hasAttribute('selected'); }, set(v) { this.toggleAttribute('selected', !!v); } },
    selected: { configurable: true, enumerable: true, get() { const p = prop(this); if (p.selected !== undefined) return p.selected; if (this.hasAttribute('selected')) return true; const s = this.closest('select'); return !!s && !s.multiple && !s.options.some((o) => prop(o).selected || o.hasAttribute('selected')) && s.options[0] === this; }, set(v) { const s = this.closest('select'); if (v && s && !s.multiple) for (const o of s.options) prop(o).selected = false; prop(this).selected = !!v; showSelect(s); } },
    index: { get() { const s = this.closest('select'); return s ? s.options.indexOf(this) : 0; } },
  });
  const Select = element('HTMLSelectElement', 'select', 'name autocomplete', 'disabled required multiple', 'size');
  Object.defineProperties(Select.prototype, {
    type: { get() { return this.multiple ? 'select-multiple' : 'select-one'; } }, options: { get() { return listOf(native.query(this[ID], 'option', true), HTMLCollection); } }, length: { get() { return this.options.length; } },
    selectedOptions: { get() { return this.options.filter((o) => o.selected); } },
    selectedIndex: { get() { return this.options.findIndex((o) => o.selected); }, set(i) { this.options.forEach((o, n) => { prop(o).selected = n === i; }); showSelect(this); } },
    value: { configurable: true, enumerable: true, get() { const o = this.options.find((o) => o.selected); return o ? o.value : ''; }, set(v) { for (const o of this.options) prop(o).selected = o.value === String(v); showSelect(this); } }, ...valid,
  });
  mix(Select.prototype, validation);
  // select[2] is its third option, and form[2] its third control, as far as anything counts.
  const indexed = (proto, list) => { for (let i = 0; i < 512; i++) Object.defineProperty(proto, i, { configurable: true, get() { return list(this)[i]; } }); };
  indexed(Select.prototype, (select) => select.options);
  const Form = element('HTMLFormElement', 'form', 'name target', 'noValidate'); Object.defineProperties(Form.prototype, { method: { get() { const m = (this.getAttribute('method') || '').toLowerCase(); return /^(post|dialog)$/.test(m) ? m : 'get'; }, set(v) { this.setAttribute('method', v); } }, enctype: { get() { const t = (this.getAttribute('enctype') || '').toLowerCase(); return /^(multipart\/form-data|text\/plain)$/.test(t) ? t : 'application/x-www-form-urlencoded'; }, set(v) { this.setAttribute('enctype', v); } } }); urlProperty(Form, 'action');
  Object.defineProperties(Form.prototype, { elements: { get() { const l = listOf(native.query(this[ID], 'input, select, textarea, button', true), HTMLCollection).filter((e) => e.form === this), id = this.getAttribute('id'); if (id && this.isConnected) for (const e of document.querySelectorAll(`[form="${CSS.escape(id)}"]`)) if (/^(input|select|textarea|button)$/.test(e.localName) && !l.includes(e)) l.push(e); for (const e of l) { const n = e.getAttribute('name') || e.id; if (n && !(n in l)) l[n] = e; } return l; } }, length: { get() { return this.elements.length; } } });
  indexed(Form.prototype, (form) => form.elements);
  Object.assign(Form.prototype, {
    submit() { submitForm(this, null); },
    requestSubmit(submitter) { if (!this.noValidate && !(submitter && submitter.hasAttribute('formnovalidate')) && !this.checkValidity()) { const bad = [...this.elements].find((e) => e.checkValidity && !e.checkValidity()); if (bad) bad.focus(); return; } if (this.dispatchEvent(new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter: submitter || null }))) submitForm(this, submitter); },
    reset() { this.dispatchEvent(new Event('reset', { bubbles: true, cancelable: true })); for (const e of this.elements) if ('defaultValue' in e) e.value = e.defaultValue; },
    checkValidity() { return [...this.elements].every((e) => !e.checkValidity || e.checkValidity()); }, reportValidity() { return this.checkValidity(); },
  });
  const submitForm = (form, submitter) => {
    const choice = (name) => (submitter && submitter.getAttribute('form' + name)) ?? form.getAttribute(name) ?? '';
    const method = choice('method').toLowerCase(), encoding = choice('enctype').toLowerCase();
    if (method === 'dialog') { const dialog = form.closest('dialog'); if (dialog && dialog.close) dialog.close(submitter ? submitter.value : undefined); return; }
    const data = new FormData(form, submitter), lines = (s) => s.replace(/\r\n|\r|\n/g, '\r\n'), plain = (v) => lines(v instanceof Blob ? v.name : v);
    let url; try { url = new URL(choice('action') || location.href, document.baseURI); } catch { return; }
    if (!/^https?:$/.test(url.protocol)) { if (url.protocol !== 'javascript:') native.log('form: cannot send to ' + url.protocol); return; }
    const params = new URLSearchParams(); for (const [n, v] of data) params.append(lines(n), plain(v));
    if (method !== 'post') { url.search = params.toString(); native.navigate(url.href); return; }
    const headers = new Headers(); let body;
    if (encoding === 'multipart/form-data') { for (const e of data._l) if (!(e[1] instanceof Blob)) e[1] = lines(e[1]); body = packBody(data, headers); }
    else if (encoding === 'text/plain') { headers.set('content-type', 'text/plain'); body = encoder.encode([...data].map(([n, v]) => `${lines(n)}=${plain(v)}\r\n`).join('')); }
    else { headers.set('content-type', 'application/x-www-form-urlencoded'); body = encoder.encode(params.toString()); }
    native.navigate(url.href, headers.get('content-type'), body);
  };
  element('SVGGraphicsElement', 'g use', '', '', '', SVGElement); element('SVGSVGElement', 'svg', '', '', '', SVGElement);
  for (const [n, t] of [['Path', 'path'], ['Circle', 'circle'], ['Rect', 'rect'], ['Line', 'line'], ['Ellipse', 'ellipse'], ['Polygon', 'polygon'], ['Polyline', 'polyline'], ['Text', 'text'], ['Defs', 'defs'], ['Symbol', 'symbol']]) element(`SVG${n}Element`, t, '', '', '', SVGElement);
  const svgNames = new Set('svg g use path circle rect line ellipse polygon polyline text tspan defs symbol lineargradient radialgradient stop clippath mask filter pattern marker foreignobject'.split(' '));
  const elementClass = (id) => { const name = native.name(id); return Object.hasOwn(classes, name) ? classes[name] : svgNames.has(name) ? SVGElement : HTMLElement; };

  // ---- Document ----
  let activeElement = null, readyState = 'loading', currentScript = null;
  const moveFocus = (next) => {
    const previous = activeElement; if (previous === next) return;
    activeElement = next; native.focus(next ? next[ID] : -1);
    if (previous && previous.isConnected) { previous.dispatchEvent(new FocusEvent('blur', { composed: true, relatedTarget: next })); previous.dispatchEvent(new FocusEvent('focusout', { composed: true, bubbles: true, relatedTarget: next })); }
    if (next && activeElement === next) { next.dispatchEvent(new FocusEvent('focus', { composed: true, relatedTarget: previous })); next.dispatchEvent(new FocusEvent('focusin', { composed: true, bubbles: true, relatedTarget: previous })); }
  };
  // ---- Speech ----
  let speechCount = 0; const speeches = new Map();
  class SpeechRecognitionEvent extends Event { constructor(type, init = {}) { super(type, init); this.resultIndex = init.resultIndex || 0; this.results = init.results || []; } }
  class SpeechRecognitionErrorEvent extends Event { constructor(type, init = {}) { super(type, init); this.error = init.error || ''; this.message = init.message || ''; } }
  class SpeechRecognition extends EventTarget {
    constructor() { super(); this._id = 0; this._results = []; this.lang = ''; this.continuous = this.interimResults = false; this.maxAlternatives = 1; this.grammars = []; }
    start() { if (this._id) throw new DOMException('Recognition has already started.', 'InvalidStateError'); this._id = ++speechCount; this._results = []; this._begun = this._sounded = false; speeches.set(this._id, this); native.speechStart(this._id, String(this.lang || document.documentElement.lang || ''), this.continuous, this.interimResults); }
    stop() { if (this._id) native.speechStop(this._id); }
    abort() { if (this._id) native.speechAbort(this._id); }
    _fire(type) { this.dispatchEvent(new Event(type)); }
    _heard(kind, a, b, c) {
      if (kind === 'start') { this._begun = true; this._fire('start'); this._fire('audiostart'); }
      else if (kind === 'sound') { this._sounded = true; this._fire('soundstart'); this._fire('speechstart'); }
      else if (kind === 'result') {
        const result = [{ transcript: c, confidence: +b || 0 }]; result.isFinal = a === 'final'; result.item = (i) => result[i];
        if (this._results.length && !this._results.at(-1).isFinal) this._results.pop(); this._results.push(result); const results = [...this._results]; results.item = (i) => results[i];
        if (result.isFinal && !c) this.dispatchEvent(new SpeechRecognitionEvent('nomatch', { results })); else this.dispatchEvent(new SpeechRecognitionEvent('result', { resultIndex: results.length - 1, results }));
      } else if (kind === 'error') this.dispatchEvent(new SpeechRecognitionErrorEvent('error', { error: a, message: b }));
      else if (kind === 'end') { speeches.delete(this._id); this._id = 0; if (this._sounded) { this._fire('speechend'); this._fire('soundend'); } if (this._begun) this._fire('audioend'); this._fire('end'); }
    }
  }
  addHandlers(SpeechRecognition.prototype, 'start audiostart soundstart speechstart speechend soundend audioend result nomatch error end'.split(' '));
  // ---- Fonts ----
  let fontCount = 0; const fontWaiters = new Set();
  const fontSources = (text) => { const list = [], pattern = /(url|local)\(\s*(?:"([^"]*)"|'([^']*)'|([^)]*?))\s*\)/g; let m; while ((m = pattern.exec(text))) list.push([m[1], m[2] ?? m[3] ?? m[4]]); return list; };
  class FontFace {
    constructor(family, source, descriptors = {}) {
      this._id = ++fontCount; this._source = source; this._bytes = null; this.status = 'unloaded'; this.family = String(family).replace(/^(["'])(.*)\1$/, '$2');
      for (const [name, value] of [['style', 'normal'], ['weight', 'normal'], ['stretch', 'normal'], ['unicodeRange', 'U+0-10FFFF'], ['variant', 'normal'], ['featureSettings', 'normal'], ['variationSettings', 'normal'], ['display', 'auto'], ['ascentOverride', 'normal'], ['descentOverride', 'normal'], ['lineGapOverride', 'normal'], ['sizeAdjust', '100%']]) this[name] = descriptors[name] === undefined ? value : String(descriptors[name]);
      this._loaded = new Promise((resolve, reject) => { this._resolve = resolve; this._reject = reject; }); this._loaded.catch(() => { });
      if (typeof source !== 'string') this.load().catch(() => { });
    }
    get loaded() { return this._loaded; }
    load() { if (this.status === 'unloaded') { this.status = 'loading'; this._fetch().then((bytes) => { this._bytes = bytes; this.status = 'loaded'; if (fontSet._own.has(this)) this._add(); this._resolve(this); }, (e) => { this.status = 'error'; this._reject(e); }); } return this._loaded; }
    async _fetch() {
      const fail = () => new DOMException(`Failed to load the font ${this.family}.`, 'NetworkError');
      if (typeof this._source !== 'string') { const s = this._source, bytes = ArrayBuffer.isView(s) ? new Uint8Array(s.buffer, s.byteOffset, s.byteLength) : new Uint8Array(s); if (!native.readFont(bytes)) throw new DOMException('Invalid font data.', 'SyntaxError'); return bytes; }
      for (const [kind, where] of fontSources(this._source)) {
        if (kind !== 'url') continue;
        try { const reply = await fetch(new URL(where, document.baseURI)); const bytes = new Uint8Array(await reply.arrayBuffer()); if (reply.ok && native.readFont(bytes)) return bytes; } catch (_) { /* the next one may work */ }
      }
      throw fail();
    }
    _css() { return `font-family:"${this.family.replace(/["\\]/g, '')}";font-weight:${this.weight};font-style:${this.style};unicode-range:${this.unicodeRange};size-adjust:${this.sizeAdjust};ascent-override:${this.ascentOverride};descent-override:${this.descentOverride};line-gap-override:${this.lineGapOverride}`; }
    _add() { if (this._bytes) native.addFont(this._id, this._css(), this._bytes); }
  }
  class FontFaceSet extends EventTarget {
    constructor() { super(); this._own = new Set(); }
    get status() { return native.fontsBusy() || [...this._own].some((f) => f.status === 'loading') ? 'loading' : 'loaded'; }
    get ready() { return this._until(() => this.status === 'loaded').then(() => this); }
    _until(test) { return test() ? Promise.resolve() : new Promise((resolve) => fontWaiters.add({ test, resolve })); }
    add(face) { if (!this._own.has(face)) { this._own.add(face); face._add(); } return this; }
    delete(face) { const had = this._own.delete(face); if (had) native.removeFont(face._id); return had; }
    clear() { for (const face of [...this._own]) this.delete(face); }
    has(face) { return this._own.has(face); }
    _all() { const list = [], f = native.fontFaces(); for (let i = 0; i < f.length; i += 4) { const face = Object.create(FontFace.prototype); Object.assign(face, { family: f[i], weight: f[i + 1], style: f[i + 2], status: f[i + 3], _loaded: Promise.resolve() }); face.load = () => this.load(`${face.style} ${face.weight.split(' ')[0]} 16px "${face.family}"`).then(() => face); list.push(face); } return [...list, ...this._own]; }
    get size() { return this._all().length; }
    values() { return this._all().values(); } keys() { return this.values(); } entries() { return this._all().map((f) => [f, f]).values(); } [Symbol.iterator]() { return this.values(); }
    forEach(call, self) { for (const f of this._all()) call.call(self, f, f, this); }
    _style(font) { return `font:${font}`; }
    check(font, text = ' ') { return native.wantFonts(this._style(font), String(text)); }
    load(font, text = ' ') {
      const names = String(font).toLowerCase(), mine = [...this._own].filter((f) => names.includes(f.family.toLowerCase())); for (const f of mine) f.load().catch(() => { });
      const style = this._style(font); native.wantFonts(style, String(text));
      return this._until(() => native.wantFonts(style, String(text)) && mine.every((f) => f.status !== 'loading')).then(() => this._all().filter((f) => f.status === 'loaded' && names.includes(f.family.toLowerCase())));
    }
  }
  addHandlers(FontFaceSet.prototype, ['loading', 'loadingdone', 'loadingerror']);
  const fontSet = new FontFaceSet();
  class Range {
    constructor() { this.startContainer = this.endContainer = this.commonAncestorContainer = document; this.startOffset = this.endOffset = 0; }
    get collapsed() { return this.startContainer === this.endContainer && this.startOffset === this.endOffset; }
    setStart(n, o) { this.startContainer = n; this.startOffset = o; } setEnd(n, o) { this.endContainer = n; this.endOffset = o; }
    selectNode(n) { this.startContainer = this.endContainer = n; } selectNodeContents(n) { this.startContainer = this.endContainer = this.commonAncestorContainer = n; } collapse() { } cloneRange() { return Object.assign(new Range(), this); } detach() { }
    getBoundingClientRect() { const n = this.startContainer; const e = n.nodeType === 1 ? n : n.parentElement; return e ? e.getBoundingClientRect() : new DOMRect(); }
    getClientRects() { const r = this.getBoundingClientRect(); return r.width ? [r] : []; }
    createContextualFragment(html) { const t = document.createElement('div'); t.innerHTML = html; const f = document.createDocumentFragment(); for (const node of scriptsIn(t)) prop(node).started = false; f.append(...t.childNodes); return f; }
    deleteContents() { } toString() { return this.startContainer.textContent || ''; }
  }
  // A place between nodes, as one in text.
  const textPoint = (node, offset) => {
    if (node.nodeType === 3) return [node, Math.min(offset, node.data.length)];
    const texts = (n, list = []) => { if (n.nodeType === 3) list.push(n); else for (const c of n.childNodes) texts(c, list); return list; };
    for (let i = offset; i < node.childNodes.length; i++) { const t = texts(node.childNodes[i]); if (t.length) return [t[0], 0]; }
    for (let i = Math.min(offset, node.childNodes.length) - 1; i >= 0; i--) { const t = texts(node.childNodes[i]); if (t.length) return [t.at(-1), t.at(-1).data.length]; }
    return null;
  };
  const selectionObject = new (class Selection {
    _get() { const m = native.marked(); return m ? [wrap(m[0]), m[1], wrap(m[2]), m[3]] : null; }
    _set(a, ao, b, bo) { const from = textPoint(a, ao), to = textPoint(b, bo); if (from && to) native.mark(from[0][ID], from[1], to[0][ID], to[1]); else native.mark(-1, 0, -1, 0); Promise.resolve().then(() => document.dispatchEvent(new Event('selectionchange'))); }
    get anchorNode() { const m = this._get(); return m && m[0]; } get anchorOffset() { const m = this._get(); return m ? m[1] : 0; } get focusNode() { const m = this._get(); return m && m[2]; } get focusOffset() { const m = this._get(); return m ? m[3] : 0; }
    get baseNode() { return this.anchorNode; } get extentNode() { return this.focusNode; } get isCollapsed() { const m = this._get(); return !m || m[0] === m[2] && m[1] === m[3]; } get rangeCount() { return this._get() ? 1 : 0; } get type() { return !this._get() ? 'None' : this.isCollapsed ? 'Caret' : 'Range'; }
    get direction() { const m = this._get(); if (!m || this.isCollapsed) return 'none'; return m[0] === m[2] ? (m[1] <= m[3] ? 'forward' : 'backward') : m[0].compareDocumentPosition(m[2]) & 4 ? 'forward' : 'backward'; }
    getRangeAt(i) { const m = this._get(); if (!m || i) throw new DOMException('There is no such range.', 'IndexSizeError'); const r = new Range(), back = this.direction === 'backward'; r.setStart(...(back ? [m[2], m[3]] : [m[0], m[1]])); r.setEnd(...(back ? [m[0], m[1]] : [m[2], m[3]])); return r; }
    addRange(r) { if (!this.rangeCount) this._set(r.startContainer, r.startOffset, r.endContainer, r.endOffset); } removeAllRanges() { native.mark(-1, 0, -1, 0); } empty() { this.removeAllRanges(); } removeRange() { this.removeAllRanges(); }
    collapse(n, o = 0) { if (n) this._set(n, o, n, o); else this.removeAllRanges(); } setPosition(n, o) { this.collapse(n, o); } extend(n, o = 0) { const m = this._get(); if (m) this._set(m[0], m[1], n, o); } setBaseAndExtent(a, ao, b, bo) { this._set(a, ao, b, bo); } selectAllChildren(n) { this._set(n, 0, n, n.childNodes.length); }
    collapseToStart() { const r = this.getRangeAt(0); this.collapse(r.startContainer, r.startOffset); } collapseToEnd() { const r = this.getRangeAt(0); this.collapse(r.endContainer, r.endOffset); }
    containsNode(n) { const m = this._get(); return !!m && (n.contains(m[0]) || n.contains(m[2])); } modify() { } deleteFromDocument() { } toString() { return native.markedText(); }
  })();
  const NodeFilter = { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 1, SHOW_TEXT: 4, SHOW_COMMENT: 128 };
  class TreeWalker {
    constructor(root, show, filter) { this.root = this.currentNode = root; this.whatToShow = show; this.filter = filter; }
    _test(n) { if (!((1 << (n.nodeType - 1)) & this.whatToShow)) return 3; const f = this.filter; return f ? (typeof f === 'function' ? f(n) : f.acceptNode(n)) : 1; }
    nextNode() { let n = this.currentNode, verdict = 1; for (; ;) { let next = verdict !== 2 ? n.firstChild : null; while (!next) { if (n === this.root) return null; next = n.nextSibling; if (!next) { n = n.parentNode; if (!n) return null; } } n = next; verdict = this._test(n); if (verdict === 1) return this.currentNode = n; } }
    parentNode() { let n = this.currentNode; while (n && n !== this.root) { n = n.parentNode; if (n && this._test(n) === 1) return this.currentNode = n; } return null; }
    firstChild() { for (const n of this.currentNode.childNodes) if (this._test(n) === 1) return this.currentNode = n; return null; }
    nextSibling() { let n = this.currentNode; while ((n = n.nextSibling)) if (this._test(n) === 1) return this.currentNode = n; return null; }
  }
  class Document extends Node {
    get documentElement() { return this.children[0] || null; }
    get head() { return this.querySelector('head'); } get body() { return this.querySelector('body'); }
    get title() { const t = this.querySelector('title'); return t ? t.textContent.trim().replace(/\s+/g, ' ') : ''; }
    set title(v) { let t = this.querySelector('title'); if (!t) { t = this.createElement('title'); this.head.appendChild(t); } t.textContent = v; }
    get readyState() { return readyState; } get currentScript() { return currentScript; }
    get activeElement() { let e = this.deepActive(); while (e && shadowsUsed) { const root = e.getRootNode(); if (!(root instanceof ShadowRoot)) break; e = root.host; } return e || this.body; }
    get defaultView() { return global; } get documentURI() { return native.url(); } get URL() { return native.url(); } get location() { return location; } set location(v) { location.href = v; }
    get baseURI() { const b = this.querySelector('base[href]'); return b ? native.resolve(native.url(), b.getAttribute('href')) || native.url() : native.url(); }
    get cookie() { return native.cookie(); } set cookie(v) { native.setCookie(String(v)); }
    get domain() { return location.hostname; } get referrer() { return ''; } get characterSet() { return 'UTF-8'; } get charset() { return 'UTF-8'; } get contentType() { return 'text/html'; } get compatMode() { return 'CSS1Compat'; } get doctype() { return { name: 'html' }; }
    get hidden() { return false; } get visibilityState() { return 'visible'; } get scrollingElement() { return this.documentElement; } get fullscreenElement() { return null; }
    get styleSheets() { return allSheets(this); } get adoptedStyleSheets() { return adoptedList(this); } set adoptedStyleSheets(v) { adoptSheets(this, v); }
    deepActive() { return activeElement && activeElement.isConnected ? activeElement : null; }
    get fonts() { return fontSet; }
    get implementation() { return { createHTMLDocument: () => new DOMParser().parseFromString('', 'text/html'), hasFeature: () => true }; }
    get forms() { return this.getElementsByTagName('form'); } get images() { return this.getElementsByTagName('img'); } get links() { return this.querySelectorAll('a[href]'); } get scripts() { return this.getElementsByTagName('script'); }
    createElement(name) {
      name = String(name); if (!/^[a-zA-Z][^\s/>\0]*$/.test(name)) throw new DOMException(`'${name}' is not a valid name.`, 'InvalidCharacterError');
      const e = wrap(native.createElement(name)); namespaces.set(e, HTML_NS); if (definitions.size && e.localName.includes('-')) upgrade(e); return e;
    }
    createElementNS(ns, name) { const e = wrap(native.createElement(String(name).replace(/^.*:/, ''))); if (ns) namespaces.set(e, ns); if (ns === SVG_NS && !(e instanceof SVGElement)) Object.setPrototypeOf(e, SVGElement.prototype); return e; }
    createTextNode(data) { return wrap(native.createText(String(data))); } createComment(data) { return wrap(native.createComment(String(data))); } createDocumentFragment() { return wrap(native.createFragment()); }
    createAttribute(name) { return { name, value: '' }; }
    createEvent(kind) { const C = { customevent: CustomEvent, mouseevents: MouseEvent, mouseevent: MouseEvent, uievents: UIEvent, keyboardevent: KeyboardEvent }[String(kind).toLowerCase()] || Event; return new C(''); }
    createRange() { return new Range(); } createTreeWalker(root, show = 0xFFFFFFFF, filter = null) { return new TreeWalker(root, show >>> 0, filter); }
    createNodeIterator(root, show, filter) { return this.createTreeWalker(root, show, filter); }
    importNode(node, deep) { return node.cloneNode(deep); } adoptNode(node) { node.remove && node.remove(); return node; }
    getElementById(id) { return wrap(native.byId(this[ID], String(id))); }
    getElementsByName(name) { return this.querySelectorAll(`[name="${CSS.escape(name)}"]`); }
    elementFromPoint(x, y) { return pointed(x, y, this); } elementsFromPoint(x, y) { const list = []; for (let e = pointed(x, y, this); e; e = e.parentElement) list.push(e); return list; }
    hasFocus() { return true; } getSelection() { return selectionObject; } execCommand(...a) { return runCommand(...a); } queryCommandSupported(name) { return /^(copy|cut|inserttext|selectall)$/i.test(name); } queryCommandEnabled(name) { return this.queryCommandSupported(name); }
    open() { if (readyState !== 'loading') openDocument(); return this; } close() { finishWriting(); } write(...text) { writeDocument(text.map(String).join('')); } writeln(...text) { writeDocument(text.map(String).join('') + '\n'); }
    getAnimations() { return []; }
  }
  mix(Document.prototype, parentMixin);
  addHandlers(Document.prototype, [...HANDLED, 'readystatechange', 'visibilitychange', 'selectionchange', 'DOMContentLoaded']);
  define(global, 'HTMLDocument', Document); define(global, 'XMLDocument', Document);
  const document = wrap(0);
  class DOMParser { parseFromString(text) { const root = document.createElement('div'); root.innerHTML = String(text); const doc = Object.create(root); const find = (s) => root.querySelector(s); Object.defineProperties(doc, { body: { get: () => root }, documentElement: { get: () => root }, head: { get: () => root }, title: { get: () => (find('title') || {}).textContent || '' }, querySelector: { value: find }, querySelectorAll: { value: (s) => root.querySelectorAll(s) }, getElementById: { value: (id) => wrap(native.byId(root[ID], id)) }, ...Object.fromEntries(['createElement', 'createElementNS', 'createTextNode', 'createComment', 'createDocumentFragment', 'importNode', 'adoptNode', 'createRange', 'createTreeWalker'].map((n) => [n, { value: (...a) => document[n](...a) }])) }); return doc; } }
  class XMLSerializer { serializeToString(node) { return node.outerHTML ?? node.textContent; } }

  // The bytes behind a data: or blob: address, null if there are none, undefined for any other.
  const blobs = new Map();
  const localBytes = (url) => {
    if (url.startsWith('blob:')) { const blob = blobs.get(url.split('#')[0]); return blob ? blob._b : null; }
    if (!/^data:/i.test(url)) return undefined;
    const comma = url.indexOf(','); if (comma < 0) return null;
    const body = url.slice(comma + 1).split('#')[0];
    try { if (!/;\s*base64\s*$/i.test(url.slice(5, comma))) return encoder.encode(decodeURIComponent(body)); const text = atob(decodeURIComponent(body)); return Uint8Array.from(text, (c) => c.charCodeAt(0)); } catch (_) { return null; }
  };
  // Starts whatever an element loads once it is in the document.
  const activate = (node) => {
    const p = prop(node);
    switch (node.localName) {
      case 'script': {
        if (p.started) return;
        const type = (node.getAttribute('type') || '').trim(), module = type === 'module';
        if (!module && type && !/javascript$/.test(type)) return;
        const src = node.src;
        if (!src && !node.textContent) return;
        p.started = true;
        if (module) (src ? import(src) : Promise.reject(new Error('inline module scripts cannot be added later'))).then(() => node.dispatchEvent(new Event('load')), (e) => { report(e); node.dispatchEvent(new Event('error')); });
        else if (src) native.load(node[ID], 'script', src);
        else { const before = currentScript; currentScript = node; try { native.evaluate(node.textContent, native.url()); } catch (e) { report(e); } currentScript = before; }
        return;
      }
      case 'link': {
        const rel = (node.getAttribute('rel') || '').toLowerCase().split(/\s+/), href = node.href;
        if (!href || p.href === href) return;
        if (rel.includes('stylesheet')) { p.href = href; native.load(node[ID], 'stylesheet', href); }
        else if (rel.includes('modulepreload') || rel.includes('preload') || rel.includes('prefetch')) { p.href = href; setTimeout(() => node.dispatchEvent(new Event('load'))); }
        return;
      }
      case 'video': case 'audio': mediaActivated(node); return;
      case 'img': {
        const src = native.pictureSource(node[ID]) || ''; if (!src || p.src === src) return;
        p.src = src; p.loaded = p.failed = false; p.clean = undefined;
        let url = src; try { url = new URL(src, document.baseURI).href; } catch (_) { /* it will fail to load */ }
        const bytes = localBytes(url);
        if (bytes !== undefined) { addTimer(() => { if (p.src !== src) return; const ok = bytes !== null && !!native.setPicture(node[ID], bytes); p.clean = ok; hooks.notify(node[ID], ok ? 'load' : 'error'); }, 0, false, []); return; }
        const cross = node.getAttribute('crossorigin'); p.cross = cross !== null;
        native.load(node[ID], 'picture', url, cross === null ? '' : cross === 'use-credentials' ? cross : 'anonymous'); return;
      }
    }
  };
  // ---- document.write ----
  // While a script of the page runs, what it writes goes right after it. After that, writing starts a new page.
  let written = null;
  const isWhole = (html) => {
    // Nothing is left open: no tag cut off, and no element waiting for its end.
    const open = []; let at = 0;
    for (; ;) {
      const lt = html.indexOf('<', at); if (lt < 0) return !open.length;
      if (html.startsWith('<!--', lt)) { const end = html.indexOf('-->', lt); if (end < 0) return false; at = end + 3; continue; }
      const tag = /^<(\/?)([a-zA-Z][^\s/>]*)((?:"[^"]*"|'[^']*'|[^"'>])*)>/.exec(html.slice(lt));
      if (!tag) { if (/^<\/?[a-zA-Z!]/.test(html.slice(lt)) || lt === html.length - 1) return false; at = lt + 1; continue; }
      const name = tag[2].toLowerCase(); at = lt + tag[0].length;
      if (tag[1]) { const index = open.lastIndexOf(name); if (index >= 0) open.length = index; continue; }
      if (/^(area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)$/.test(name) || tag[3].endsWith('/')) continue;
      if (/^(script|style|textarea|title)$/.test(name)) { const end = html.slice(at).search(new RegExp('</' + name + '[\\s>]', 'i')); if (end < 0) return false; at += end; }
      open.push(name);
    }
  };
  const runWritten = (nodes) => {
    for (const node of nodes) {
      if (node.nodeType !== 1) continue;
      for (const script of scriptsIn(node)) {
        const p = prop(script), type = (script.getAttribute('type') || '').trim();
        if (!script.isConnected || (type && !/javascript$/.test(type))) { p.started = false; if (script.isConnected) activate(script); continue; }
        p.started = true;
        const src = script.src, source = src ? native.fetchNow(src) : script.textContent;
        if (source === null) { script.dispatchEvent(new Event('error')); continue; }
        const outer = [currentScript, written]; currentScript = script; written = null;
        try { native.evaluate(source, src || native.url()); } catch (e) { report(e); }
        flushWritten(true); [currentScript, written] = outer;
        if (src) script.dispatchEvent(new Event('load'));
      }
      for (const other of listOf(native.query(node[ID], 'link, img', true))) activate(other);
      activate(node);
    }
  };
  const flushWritten = (all) => {
    if (!written || !written.html || (!all && !isWhole(written.html))) return;
    const box = document.createElement('div'); box.innerHTML = written.html; written.html = '';
    const nodes = box.childNodes, after = written.after;
    if (!after.parentNode) return;
    for (const node of nodes) { written.after.after(node); written.after = node; }
    runWritten(nodes);
  };
  const writeDocument = (html) => {
    if (opened) { opened.html += html; return; }
    if (currentScript && readyState === 'loading') { if (!written) written = { after: currentScript, html: '' }; written.html += html; flushWritten(false); return; }
    // Scripts that were put off may not throw away the page.
    if (currentScript || readyState === 'loading') { native.log('warning: document.write was ignored in a script that does not block the page'); return; }
    openDocument(); opened.html += html;
  };
  let opened = null;
  const openDocument = () => {
    if (opened) return; opened = { html: '' };
    document.head.replaceChildren(); document.body.replaceChildren();
    // A page that forgets to close what it opened is shown all the same.
    addTimer(finishWriting, 0, false, []);
  };
  const finishWriting = () => {
    if (!opened) { flushWritten(true); return; }
    const html = opened.html; opened = null; if (!html) return;
    const body = /<body([^>]*)>/i.exec(html), box = document.createElement('div'); box.innerHTML = html;
    if (body) { const holder = document.createElement('div'); holder.innerHTML = `<i ${body[1]}></i>`; for (const a of holder.firstChild.attributes) document.body.setAttribute(a.name, a.value); }
    const nodes = box.childNodes; document.body.replaceChildren(...nodes); runWritten(nodes);
  };
  for (const id of native.roots()) { shadowsUsed = true; rootRefs.add(id); }
  // What the page came with has been loaded already.
  for (const node of listOf(native.query(0, 'script, link, img', true))) { const p = prop(node); p.started = p.loaded = true; p.href = node.href; p.src = node.getAttribute('src'); }

  // ---- Timers and tasks ----
  let timerId = 0, frameId = 0, nesting = 0;
  const timers = new Map(); let frames = new Map(), idle = [];
  const addTimer = (callback, delay, repeat, args) => {
    const wait = Math.max(+delay || 0, repeat || nesting > 4 ? 4 : 0);
    const id = ++timerId;
    timers.set(id, { callback, at: native.now() + wait, wait, repeat, args, nesting: nesting + 1, order: id });
    return id;
  };
  const clear = (id) => { timers.delete(id); };
  const runOneTimer = (now) => {
    let next = null, nextId = 0;
    for (const [id, t] of timers) if (t.at <= now && (!next || t.at < next.at || (t.at === next.at && t.order < next.order))) { next = t; nextId = id; }
    if (!next) return false;
    if (next.repeat) { next.at = now + next.wait; next.order = ++timerId; } else timers.delete(nextId);
    nesting = next.nesting;
    try { if (typeof next.callback === 'function') next.callback.apply(global, next.args); else native.evaluate(String(next.callback), 'timer'); } catch (e) { report(e); }
    nesting = 0;
    return true;
  };
  // Ports. A pair starts in one page; an end handed to another page in a message goes on
  // working, its messages carried the way the pages' own are, under a mark no page's data has.
  const PORT_MARK = '\u0001port:', farPorts = new Map();
  const transferOf = (options) => { const list = Array.isArray(options) ? options : options && typeof options === 'object' && options.transfer || []; return [...list].filter((item) => item instanceof MessagePort); };
  // Hands ports over to the page a route leads to. Returns the names they go by there.
  const sendPorts = (ports, route) => ports.map((port) => {
    const near = port._other, name = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
    port._other = null; port._gone = true;
    if (near) { near._other = null; near._far = { name, route }; farPorts.set(name, near); }
    return name;
  });
  const takePorts = (names, route) => (names || []).map((name) => { const port = new MessagePort(); port._far = { name: String(name), route }; farPorts.set(String(name), port); return port; });
  const sendFar = (route, name, ports, data) => native.postMessage(route[0], route[1], PORT_MARK + JSON.stringify({ c: name, p: sendPorts(ports, route), d: pack(data) }), '*');
  class MessagePort extends EventTarget {
    postMessage(data, options) {
      const ports = transferOf(options).filter((port) => port !== this);
      if (this._gone) return;
      if (this._far) { sendFar(this._far.route, this._far.name, ports, data); return; }
      const other = this._other; if (other) other._arrive(new MessageEvent('message', { data, ports }));
    }
    _arrive(event) { if (this._closed) return; if (this._started) addTimer(() => this.dispatchEvent(event), 0, false, []); else (this._waiting ||= []).push(event); }
    start() { if (this._started) return; this._started = true; const waiting = this._waiting || []; this._waiting = null; for (const event of waiting) this._arrive(event); }
    close() { this._closed = true; if (this._far) farPorts.delete(this._far.name); }
  }
  addHandlers(MessagePort.prototype, ['message', 'messageerror']);
  // Setting the handler starts a port, as the standard has it.
  { const plain = Object.getOwnPropertyDescriptor(MessagePort.prototype, 'onmessage'); Object.defineProperty(MessagePort.prototype, 'onmessage', { ...plain, set(value) { plain.set.call(this, value); this.start(); } }); }
  class MessageChannel { constructor() { this.port1 = new MessagePort(); this.port2 = new MessagePort(); define(this.port1, '_other', this.port2); define(this.port2, '_other', this.port1); } }
  class BroadcastChannel extends EventTarget { constructor(name) { super(); this.name = name; } postMessage() { } close() { } }
  addHandlers(BroadcastChannel.prototype, ['message']);

  // ---- Observers ----
  class MutationObserver {
    constructor(callback) { this._callback = callback; this._targets = []; this._records = []; this._due = false; }
    observe(target, options = {}) { const o = { ...options }; if (o.attributes === undefined && (o.attributeFilter || o.attributeOldValue)) o.attributes = true; if (o.characterData === undefined && o.characterDataOldValue) o.characterData = true; this._targets = this._targets.filter((t) => t.target !== target); this._targets.push({ target, o }); observers.add(this); }
    disconnect() { this._targets = []; this._records = []; observers.delete(this); }
    takeRecords() { const r = this._records; this._records = []; return r; }
    _note(type, target, extra) {
      const match = this._targets.find(({ target: t, o }) => o[type] && (t === target || o.subtree && t.contains(target)) && (type !== 'attributes' || !o.attributeFilter || o.attributeFilter.includes(extra.attributeName)));
      if (!match) return;
      this._records.push({ type, target, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null, attributeName: null, attributeNamespace: null, oldValue: null, ...extra });
      if (!this._due) { this._due = true; queueMicrotask(() => { this._due = false; const records = this.takeRecords(); if (records.length) try { this._callback.call(this, records, this); } catch (e) { report(e); } }); }
    }
  }
  const layoutObservers = new Set();
  class ResizeObserver {
    constructor(callback) { this._callback = callback; this._seen = new Map(); }
    observe(target) { this._seen.set(target, null); layoutObservers.add(this); }
    unobserve(target) { this._seen.delete(target); if (!this._seen.size) layoutObservers.delete(this); }
    disconnect() { this._seen.clear(); layoutObservers.delete(this); }
    _check() {
      const entries = [];
      for (const [target, before] of this._seen) {
        const r = rectOf(target) || [0, 0, 0, 0], px = (n) => computedPx(target, n);
        const w = Math.max(0, r[2] - px('padding-left') - px('padding-right') - px('border-left-width') - px('border-right-width'));
        const h = Math.max(0, r[3] - px('padding-top') - px('padding-bottom') - px('border-top-width') - px('border-bottom-width'));
        const key = w + 'x' + h; if (key === before) continue; this._seen.set(target, key);
        const size = (a, b) => [{ inlineSize: a, blockSize: b }];
        entries.push({ target, contentRect: new DOMRect(px('padding-left'), px('padding-top'), w, h), contentBoxSize: size(w, h), borderBoxSize: size(r[2], r[3]), devicePixelContentBoxSize: size(w, h) });
      }
      if (entries.length) try { this._callback.call(this, entries, this); } catch (e) { report(e); }
      return entries.length > 0;
    }
  }
  class IntersectionObserver {
    constructor(callback, options = {}) { this._callback = callback; this._seen = new Map(); this.root = options.root || null; this.rootMargin = options.rootMargin || '0px'; this.thresholds = [].concat(options.threshold ?? 0).slice().sort(); this._margin = this.rootMargin.split(/\s+/).map((m) => parseFloat(m) || 0); this._percent = this.rootMargin.split(/\s+/).map((m) => m.endsWith('%')); }
    observe(target) { if (!this._seen.has(target)) this._seen.set(target, null); layoutObservers.add(this); }
    unobserve(target) { this._seen.delete(target); if (!this._seen.size) layoutObservers.delete(this); }
    disconnect() { this._seen.clear(); layoutObservers.delete(this); }
    takeRecords() { return []; }
    _check() {
      const [vw, vh] = native.viewport(), m = this._margin, pick = (i, size) => { const k = [0, 1, 2, 3][m.length === 1 ? 0 : m.length === 2 ? i % 2 : m.length === 3 && i === 3 ? 1 : i]; return this._percent[k] ? m[k] * size / 100 : m[k] || 0; };
      const box = { top: -pick(0, vh), right: vw + pick(1, vw), bottom: vh + pick(2, vh), left: -pick(3, vw) };
      const entries = [];
      for (const [target, before] of this._seen) {
        const r = rectOf(target), rect = r ? new DOMRect(...r) : new DOMRect();
        const w = Math.min(rect.right, box.right) - Math.max(rect.left, box.left), h = Math.min(rect.bottom, box.bottom) - Math.max(rect.top, box.top);
        const isIntersecting = !!r && w >= 0 && h >= 0, area = rect.width * rect.height;
        const ratio = isIntersecting ? (area > 0 ? Math.max(0, w) * Math.max(0, h) / area : 1) : 0;
        const step = isIntersecting ? 1 + this.thresholds.filter((t) => ratio >= t).length : 0;
        if (step === before) continue; this._seen.set(target, step);
        entries.push({ target, isIntersecting: isIntersecting && ratio >= this.thresholds[0], intersectionRatio: ratio, boundingClientRect: rect, intersectionRect: isIntersecting ? new DOMRect(Math.max(rect.left, box.left), Math.max(rect.top, box.top), w, h) : new DOMRect(), rootBounds: new DOMRect(box.left, box.top, box.right - box.left, box.bottom - box.top), time: native.now() });
      }
      if (entries.length) try { this._callback.call(this, entries, this); } catch (e) { report(e); }
      return entries.length > 0;
    }
  }
  class PerformanceObserver { observe() { } disconnect() { } takeRecords() { return []; } }
  define(PerformanceObserver, 'supportedEntryTypes', []);

  // ---- URL ----
  const PORTS = { 'http:': '80', 'https:': '443', 'ws:': '80', 'wss:': '443', 'ftp:': '21' };
  const encoder = { encode: (s) => { const out = []; for (const c of String(s).toWellFormed()) { const p = c.codePointAt(0); if (p < 0x80) out.push(p); else if (p < 0x800) out.push(0xC0 | p >> 6, 0x80 | p & 63); else if (p < 0x10000) out.push(0xE0 | p >> 12, 0x80 | p >> 6 & 63, 0x80 | p & 63); else out.push(0xF0 | p >> 18, 0x80 | p >> 12 & 63, 0x80 | p >> 6 & 63, 0x80 | p & 63); } return new Uint8Array(out); } };
  const percent = (text, pattern) => text.replace(pattern, (c) => [...encoder.encode(c)].map((b) => '%' + b.toString(16).toUpperCase().padStart(2, '0')).join(''));
  const decodePlus = (s) => { const t = s.replace(/\+/g, ' '); try { return decodeURIComponent(t); } catch (_) { return t.replace(/%[0-9a-f]{2}/gi, (m) => { try { return decodeURIComponent(m); } catch (_) { return m; } }); } };
  const encodeForm = (s) => percent(String(s), /[^A-Za-z0-9*\-._ ]/gu).replace(/ /g, '+');
  class URLSearchParams {
    constructor(init = '') {
      define(this, '_l', []); define(this, '_u', null);
      if (init && typeof init === 'object') { const pairs = typeof init[Symbol.iterator] === 'function' ? [...init] : Object.entries(init); for (const [n, v] of pairs) this._l.push([String(n), String(v)]); }
      else this._parse(String(init));
    }
    _parse(text) { this._l.length = 0; for (const part of text.replace(/^\?/, '').split('&')) if (part) { const i = part.indexOf('='); this._l.push(i < 0 ? [decodePlus(part), ''] : [decodePlus(part.slice(0, i)), decodePlus(part.slice(i + 1))]); } }
    _changed() { if (this._u) { const s = this.toString(); this._u._search = s ? '?' + s : ''; } }
    append(n, v) { this._l.push([String(n), String(v)]); this._changed(); }
    delete(n, v) { const kept = this._l.filter(([k, x]) => k !== String(n) || (v !== undefined && x !== String(v))); this._l.splice(0, Infinity, ...kept); this._changed(); }
    get(n) { const e = this._l.find(([k]) => k === String(n)); return e ? e[1] : null; } getAll(n) { return this._l.filter(([k]) => k === String(n)).map(([, v]) => v); }
    has(n, v) { return this._l.some(([k, x]) => k === String(n) && (v === undefined || x === String(v))); }
    set(n, v) { const i = this._l.findIndex(([k]) => k === String(n)); if (i < 0) this._l.push([String(n), String(v)]); else { this._l[i][1] = String(v); const kept = this._l.filter(([k], j) => j <= i || k !== String(n)); this._l.splice(0, Infinity, ...kept); } this._changed(); }
    sort() { this._l.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this._changed(); }
    forEach(f, self) { for (const [n, v] of this._l) f.call(self, v, n, this); }
    *entries() { for (const e of this._l) yield [...e]; } *keys() { for (const e of this._l) yield e[0]; } *values() { for (const e of this._l) yield e[1]; }
    [Symbol.iterator]() { return this.entries(); } get size() { return this._l.length; }
    toString() { return this._l.map(([n, v]) => encodeForm(n) + '=' + encodeForm(v)).join('&'); }
  }
  class URL {
    constructor(input, base) {
      let text = String(input).replace(/^[\0-\x20]+|[\0-\x20]+$|[\t\n\r]/g, '');
      if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(text) || (base !== undefined && /^(https?):(?!\/\/)/i.test(text))) {
        if (base === undefined) throw new TypeError(`Invalid URL: ${input}`);
        const b = new URL(base); const joined = native.resolve(b.href, text.replace(/\\/g, '/'));
        if (joined === null) throw new TypeError(`Invalid URL: ${input}`); text = joined;
      }
      const m = /^([a-zA-Z][a-zA-Z0-9+.-]*):([\s\S]*)$/.exec(text); let rest = m[2];
      const d = (n, v) => define(this, n, v);
      d('_protocol', m[1].toLowerCase() + ':'); d('_user', ''); d('_pass', ''); d('_host', ''); d('_port', ''); d('_hash', ''); d('_search', ''); d('_opaque', false);
      let i = rest.indexOf('#'); if (i >= 0) { this._hash = rest.slice(i) === '#' ? '' : percent(rest.slice(i), /[\0-\x20"<>`\x7f-\u{10ffff}]/gu); rest = rest.slice(0, i); }
      i = rest.indexOf('?'); if (i >= 0) { this._search = rest.slice(i) === '?' ? '' : percent(rest.slice(i), /[\0-\x20"<>'\x7f-\u{10ffff}]/gu); rest = rest.slice(0, i); }
      const special = this._protocol in PORTS || this._protocol === 'file:';
      if (special) rest = rest.replace(/\\/g, '/');
      if (special && this._protocol !== 'file:') rest = '//' + rest.replace(/^\/*/, '');
      if (rest.startsWith('//')) {
        rest = rest.slice(2); i = rest.indexOf('/'); let authority = i < 0 ? rest : rest.slice(0, i); rest = i < 0 ? '' : rest.slice(i);
        i = authority.lastIndexOf('@'); if (i >= 0) { const [u, ...p] = authority.slice(0, i).split(':'); this._user = u; this._pass = p.join(':'); authority = authority.slice(i + 1); }
        const pm = /:(\d*)$/.exec(authority); if (pm) { this.port = pm[1]; authority = authority.slice(0, pm.index); }
        if (special && this._protocol !== 'file:' && (!authority || /[\s<>^|%#?@\\]/.test(authority))) throw new TypeError(`Invalid URL: ${input}`);
        this._host = authority.toLowerCase();
      } else if (!special && !rest.startsWith('/')) this._opaque = true;
      d('_path', ''); this.pathname = rest;
      d('_params', null);
    }
    static canParse(u, b) { try { new URL(u, b); return true; } catch (_) { return false; } }
    static parse(u, b) { try { return new URL(u, b); } catch (_) { return null; } }
    static createObjectURL(blob) { if (!(blob instanceof Blob)) throw new TypeError('not a Blob'); const url = `blob:${location.origin}/${crypto.randomUUID()}`; blobs.set(url, blob); return url; } static revokeObjectURL(url) { blobs.delete(String(url)); }
    get protocol() { return this._protocol; } set protocol(v) { this._protocol = String(v).replace(/:.*$/, '').toLowerCase() + ':'; }
    get username() { return this._user; } set username(v) { this._user = encodeURIComponent(v); } get password() { return this._pass; } set password(v) { this._pass = encodeURIComponent(v); }
    get hostname() { return this._host; } set hostname(v) { if (v) this._host = String(v).toLowerCase(); }
    get port() { return this._port; } set port(v) { v = String(v); this._port = v === PORTS[this._protocol] ? '' : v.replace(/^0+(?=\d)/, ''); }
    get host() { return this._host + (this._port ? ':' + this._port : ''); } set host(v) { const [h, p] = String(v).split(':'); this.hostname = h; if (p !== undefined) this.port = p; }
    get origin() { return this._protocol in PORTS ? this._protocol + '//' + this.host : 'null'; }
    get pathname() { return this._path; }
    set pathname(v) {
      v = percent(String(v), /[\0-\x20"#<>?`{}\x7f-\u{10ffff}]/gu);
      if (!this._opaque) { if (!v.startsWith('/')) v = this._protocol in PORTS || this._protocol === 'file:' || v ? '/' + v : v; const out = []; const parts = v.split('/'); parts.forEach((s, i) => { if (s === '..') { if (out.length > 1) out.pop(); if (i === parts.length - 1) out.push(''); } else if (s === '.') { if (i === parts.length - 1) out.push(''); } else out.push(s); }); v = out.join('/'); }
      this._path = v;
    }
    get search() { return this._search; } set search(v) { v = String(v); this._search = !v || v === '?' ? '' : percent((v[0] === '?' ? '' : '?') + v, /[\0-\x20"#<>'\x7f-\u{10ffff}]/gu); if (this._params) this._params._parse(this._search); }
    get hash() { return this._hash; } set hash(v) { v = String(v); this._hash = !v || v === '#' ? '' : (v[0] === '#' ? '' : '#') + v; }
    get searchParams() { if (!this._params) { this._params = new URLSearchParams(this._search); this._params._u = this; } return this._params; }
    get href() { const auth = this._user ? this._user + (this._pass ? ':' + this._pass : '') + '@' : ''; return this._protocol + (this._opaque ? '' : '//') + auth + this.host + this._path + this._search + this._hash; }
    set href(v) { const u = new URL(v); for (const k of ['_protocol', '_user', '_pass', '_host', '_port', '_path', '_search', '_hash', '_opaque']) this[k] = u[k]; if (this._params) this._params._parse(this._search); }
    toString() { return this.href; } toJSON() { return this.href; }
  }

  // ---- Text, binary and crypto ----
  class TextEncoder { get encoding() { return 'utf-8'; } encode(s = '') { return encoder.encode(s); } encodeInto(s, out) { const b = encoder.encode(s); const n = Math.min(b.length, out.length); out.set(b.subarray(0, n)); return { read: s.length, written: n }; } }
  class TextDecoder {
    constructor(label = 'utf-8') { this.encoding = String(label).toLowerCase(); this._rest = []; }
    decode(input, { stream = false } = {}) {
      const view = input === undefined ? new Uint8Array() : input instanceof ArrayBuffer ? new Uint8Array(input) : new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      const b = this._rest.length ? [...this._rest, ...view] : view; this._rest = [];
      let out = '', i = 0; const parts = [];
      while (i < b.length) {
        const c = b[i]; let n = c < 0x80 ? 0 : c >= 0xC2 && c < 0xE0 ? 1 : c >= 0xE0 && c < 0xF0 ? 2 : c >= 0xF0 && c < 0xF5 ? 3 : -1;
        if (n < 0) { out += '�'; i++; continue; }
        if (i + n >= b.length && n > 0 && stream) { this._rest = [...b.slice(i)]; break; }
        let p = n === 0 ? c : c & (0x3F >> n), k = 1, ok = true;
        for (; k <= n; k++) { const d = b[i + k]; if (d === undefined || (d & 0xC0) !== 0x80) { ok = false; break; } p = p << 6 | d & 63; }
        if (!ok || (n === 2 && (p < 0x800 || (p >= 0xD800 && p < 0xE000))) || (n === 3 && (p < 0x10000 || p > 0x10FFFF))) { out += '�'; i += Math.max(1, ok ? n + 1 : k); continue; }
        out += String.fromCodePoint(p); i += n + 1;
        if (out.length > 8192) { parts.push(out); out = ''; }
      }
      parts.push(out); out = parts.join('');
      return out.charCodeAt(0) === 0xFEFF ? out.slice(1) : out;
    }
  }
  const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  const btoa = (s) => { s = String(s); let out = ''; for (let i = 0; i < s.length; i += 3) { const [a, b, c] = [s.charCodeAt(i), s.charCodeAt(i + 1), s.charCodeAt(i + 2)]; if (a > 255 || b > 255 || c > 255) throw new DOMException('The string contains characters outside of the Latin1 range.', 'InvalidCharacterError'); out += B64[a >> 2] + B64[(a & 3) << 4 | (b || 0) >> 4] + (isNaN(b) ? '=' : B64[(b & 15) << 2 | (c || 0) >> 6]) + (isNaN(c) ? '=' : B64[c & 63]); } return out; };
  const atob = (s) => { s = String(s).replace(/[\t\n\f\r ]/g, '').replace(/={1,2}$/, ''); if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) throw new DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError'); let out = '', bits = 0, n = 0; for (const c of s) { bits = bits << 6 | B64.indexOf(c); n += 6; if (n >= 8) { n -= 8; out += String.fromCharCode(bits >> n & 255); } } return out; };
  const sha256 = (data) => {
    const primes = []; for (let n = 2; primes.length < 64; n++) if (primes.every((p) => n % p)) primes.push(n);
    const frac = (x) => (x - Math.floor(x)) * 0x100000000 | 0, K = primes.map((p) => frac(Math.cbrt(p))), H = primes.slice(0, 8).map((p) => frac(Math.sqrt(p)));
    const len = data.length, m = new Uint8Array((len + 9 + 63 >> 6) << 6); m.set(data); m[len] = 0x80; const view = new DataView(m.buffer); view.setUint32(m.length - 8, len / 0x20000000); view.setUint32(m.length - 4, len << 3);
    const r = (x, n) => x >>> n | x << 32 - n, w = new Int32Array(64);
    for (let o = 0; o < m.length; o += 64) {
      for (let i = 0; i < 64; i++) w[i] = i < 16 ? view.getInt32(o + i * 4) : (r(w[i - 2], 17) ^ r(w[i - 2], 19) ^ w[i - 2] >>> 10) + w[i - 7] + (r(w[i - 15], 7) ^ r(w[i - 15], 18) ^ w[i - 15] >>> 3) + w[i - 16] | 0;
      let [a, b, c, d, e, f, g, h] = H;
      for (let i = 0; i < 64; i++) { const t1 = h + (r(e, 6) ^ r(e, 11) ^ r(e, 25)) + (e & f ^ ~e & g) + K[i] + w[i] | 0, t2 = (r(a, 2) ^ r(a, 13) ^ r(a, 22)) + (a & b ^ a & c ^ b & c) | 0; h = g; g = f; f = e; e = d + t1 | 0; d = c; c = b; b = a; a = t1 + t2 | 0; }
      [a, b, c, d, e, f, g, h].forEach((v, i) => { H[i] = H[i] + v | 0; });
    }
    const out = new DataView(new ArrayBuffer(32)); H.forEach((v, i) => out.setInt32(i * 4, v)); return out.buffer;
  };
  const bytesOf = (v) => v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  const crypto = {
    getRandomValues(array) { const b = native.random(array.byteLength); if (!b) throw new Error('no randomness available'); bytesOf(array).set(b); return array; },
    randomUUID() { const b = native.random(16); if (!b) throw new Error('no randomness available'); b[6] = b[6] & 15 | 64; b[8] = b[8] & 63 | 128; const h = [...b].map((x) => x.toString(16).padStart(2, '0')).join(''); return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`; },
    subtle: { async digest(algorithm, data) { const name = String(algorithm.name || algorithm).toUpperCase(); if (name !== 'SHA-256') throw new DOMException(name + ' is not supported.', 'NotSupportedError'); return sha256(bytesOf(data)); } },
  };

  // ---- Fetch ----
  class AbortSignal extends EventTarget {
    constructor() { super(); this.aborted = false; this.reason = undefined; }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    _abort(reason) { if (this.aborted) return; this.aborted = true; this.reason = reason === undefined ? new DOMException('The operation was aborted.', 'AbortError') : reason; this.dispatchEvent(new Event('abort')); }
    static abort(reason) { const s = new AbortSignal(); s._abort(reason); return s; }
    static timeout(ms) { const s = new AbortSignal(); addTimer(() => s._abort(new DOMException('The operation timed out.', 'TimeoutError')), ms, false, []); return s; }
    static any(list) { const s = new AbortSignal(); for (const o of list) { if (o.aborted) { s._abort(o.reason); break; } o.addEventListener('abort', () => s._abort(o.reason), { once: true }); } return s; }
  }
  addHandlers(AbortSignal.prototype, ['abort']);
  class AbortController { constructor() { this.signal = new AbortSignal(); } abort(reason) { this.signal._abort(reason); } }
  class Headers {
    constructor(init) { define(this, '_m', new Map()); if (init) for (const [n, v] of init instanceof Headers || Array.isArray(init) ? init : Object.entries(init)) this.append(n, v); }
    append(n, v) { n = String(n).toLowerCase(); v = String(v).trim(); this._m.set(n, this._m.has(n) ? this._m.get(n) + ', ' + v : v); }
    set(n, v) { this._m.set(String(n).toLowerCase(), String(v).trim()); } get(n) { return this._m.get(String(n).toLowerCase()) ?? null; } has(n) { return this._m.has(String(n).toLowerCase()); } delete(n) { this._m.delete(String(n).toLowerCase()); }
    forEach(f, self) { for (const [n, v] of this) f.call(self, v, n, this); } getSetCookie() { return []; }
    entries() { return [...this._m].sort((a, b) => a[0] < b[0] ? -1 : 1)[Symbol.iterator](); } keys() { return [...this._m.keys()].sort()[Symbol.iterator](); } values() { return [...this.entries()].map((e) => e[1])[Symbol.iterator](); } [Symbol.iterator]() { return this.entries(); }
  }
  class Blob {
    constructor(parts = [], options = {}) { const chunks = parts.map((p) => p instanceof Blob ? p._b : p instanceof ArrayBuffer || ArrayBuffer.isView(p) ? bytesOf(p) : encoder.encode(p)); const b = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0)); let o = 0; for (const c of chunks) { b.set(c, o); o += c.length; } define(this, '_b', b); this.type = String(options.type || '').toLowerCase(); }
    get size() { return this._b.length; } slice(a, b, type) { return new Blob([this._b.slice(a, b)], { type }); }
    async text() { return new TextDecoder().decode(this._b); } async arrayBuffer() { return this._b.slice().buffer; } async bytes() { return this._b.slice(); } stream() { return streamOf(this._b); }
  }
  class FileList { constructor(files) { files.forEach((file, i) => { this[i] = file; }); define(this, 'length', files.length); } item(i) { return this[i] || null; } [Symbol.iterator]() { return Array.prototype.slice.call(this)[Symbol.iterator](); } }
  class File extends Blob { constructor(parts, name, options = {}) { super(parts, options); this.name = String(name); this.lastModified = options.lastModified ?? Date.now(); } }
  class FormData {
    constructor(form, submitter) { define(this, '_l', []); if (!form) return;
      for (const e of form.elements) {
        const name = e.getAttribute('name'), type = e.type;
        if (e.disabled || e.closest('fieldset[disabled]')) continue;
        if (e.localName === 'input' && type === 'image') { if (e === submitter) for (const axis of ['x', 'y']) this.append(name ? name + '.' + axis : axis, '0'); continue; }
        if (!name) continue;
        if (e.localName === 'button' || /^(submit|button|reset)$/.test(type) && e.localName === 'input') { if (e === submitter) this.append(name, e.value); continue; }
        if (e.localName === 'input' && type === 'file') { this.append(name, new File([], '', { type: 'application/octet-stream' })); continue; }
        if (/^(checkbox|radio)$/.test(type) && !e.checked) continue;
        if (e.localName === 'select') { for (const o of e.selectedOptions) this.append(name, o.value); } else this.append(name, e.value);
      }
      const event = new Event('formdata', { bubbles: true }); define(event, 'formData', this); form.dispatchEvent(event);
    }
    append(n, v) { this._l.push([String(n), v instanceof Blob ? v : String(v)]); } set(n, v) { this.delete(n); this.append(n, v); } get(n) { const e = this._l.find(([k]) => k === n); return e ? e[1] : null; } getAll(n) { return this._l.filter(([k]) => k === n).map((e) => e[1]); } has(n) { return this._l.some(([k]) => k === n); } delete(n) { const kept = this._l.filter(([k]) => k !== n); this._l.splice(0, Infinity, ...kept); }
    forEach(f, self) { for (const [n, v] of this._l) f.call(self, v, n, this); } entries() { return this._l[Symbol.iterator](); } *keys() { for (const e of this._l) yield e[0]; } *values() { for (const e of this._l) yield e[1]; } [Symbol.iterator]() { return this.entries(); }
  }
  // ---- Streams ----
  const settled = (value) => Promise.resolve(value), hushed = (promise) => { promise.catch(() => { }); return promise; };
  const sizes = (strategy, hwm) => ({ hwm: strategy && strategy.highWaterMark !== undefined ? +strategy.highWaterMark : hwm, size: strategy && strategy.size ? (chunk) => +strategy.size(chunk) : () => 1 });
  class ReadableStreamDefaultController {
    get desiredSize() { const s = this._s; return s._state === 'errored' ? null : s._state === 'closed' ? 0 : s._hwm - s._total; }
    get byobRequest() { return null; }
    enqueue(chunk) {
      const s = this._s; if (s._state !== 'readable' || s._closing) throw new TypeError('The stream is closed.');
      const waiting = s._waiting.shift(); if (waiting) waiting.resolve({ value: chunk, done: false }); else { const size = s._size(chunk); s._q.push([chunk, size]); s._total += size; }
      s._pullMore();
    }
    close() { const s = this._s; if (s._state !== 'readable' || s._closing) throw new TypeError('The stream is closed.'); s._closing = true; if (!s._q.length) s._close(); }
    error(reason) { this._s._fail(reason); }
  }
  class ReadableStreamDefaultReader {
    constructor(stream) {
      if (stream._reader) throw new TypeError('The stream is locked.'); stream._reader = this; define(this, '_s', stream); define(this, '_byob', false);
      define(this, '_closed', hushed(new Promise((resolve, reject) => { define(this, '_end', { resolve, reject }); })));
      if (stream._state === 'closed') this._end.resolve(); if (stream._state === 'errored') this._end.reject(stream._error);
    }
    get closed() { return this._closed; }
    read(view) {
      const s = this._s; if (!s) return Promise.reject(new TypeError('The reader was released.')); s._disturbed = true;
      if (s._q.length) {
        let [chunk, size] = s._q.shift(); s._total -= size;
        if (this._byob && view) { const from = bytesOf(chunk), n = Math.min(from.length, view.byteLength), into = new Uint8Array(view.buffer, view.byteOffset, n); into.set(from.subarray(0, n)); if (n < from.length) { const rest = from.subarray(n); s._q.unshift([rest, s._size(rest)]); s._total += s._size(rest); } chunk = into; }
        if (s._closing && !s._q.length) s._close(); else s._pullMore();
        return settled({ value: chunk, done: false });
      }
      if (s._state === 'closed') return settled({ value: this._byob && view ? new Uint8Array(view.buffer, view.byteOffset, 0) : undefined, done: true });
      if (s._state === 'errored') return Promise.reject(s._error);
      const promise = new Promise((resolve, reject) => s._waiting.push({ resolve, reject })); s._pullMore();
      return !(this._byob && view) ? promise : promise.then((r) => { if (r.done) return r; s._q.unshift([r.value, s._size(r.value)]); s._total += s._size(r.value); return this.read(view); });
    }
    cancel(reason) { return this._s ? this._s._cancel(reason) : Promise.reject(new TypeError('The reader was released.')); }
    releaseLock() {
      const s = this._s; if (!s) return; const gone = new TypeError('The reader was released.');
      for (const w of s._waiting.splice(0)) w.reject(gone);
      if (s._state !== 'readable') define(this, '_closed', hushed(Promise.reject(gone))); else this._end.reject(gone);
      s._reader = null; define(this, '_s', null);
    }
  }
  class ReadableStreamBYOBReader extends ReadableStreamDefaultReader { constructor(stream) { super(stream); define(this, '_byob', true); } }
  class ReadableStream {
    constructor(source = {}, strategy) {
      source = source || {}; const { hwm, size } = sizes(strategy, source.type === 'bytes' ? 0 : 1);
      for (const [k, v] of Object.entries({ _q: [], _waiting: [], _total: 0, _hwm: hwm, _size: size, _state: 'readable', _error: undefined, _closing: false, _reader: null, _disturbed: false, _source: source, _started: false, _pulling: false, _again: false })) define(this, k, v);
      const c = Object.create(ReadableStreamDefaultController.prototype); define(c, '_s', this); define(this, '_c', c);
      const started = source.start ? source.start(c) : undefined;
      settled(started).then(() => { this._started = true; this._pullMore(); }, (e) => this._fail(e));
    }
    get locked() { return !!this._reader; }
    _pullMore() {
      const source = this._source; if (!source.pull || !this._started || this._state !== 'readable' || this._closing || !(this._waiting.length || this._hwm - this._total > 0)) return;
      if (this._pulling) { this._again = true; return; } this._pulling = true;
      let pulled; try { pulled = settled(source.pull(this._c)); } catch (e) { pulled = Promise.reject(e); }
      pulled.then(() => { this._pulling = false; if (this._again) { this._again = false; this._pullMore(); } }, (e) => this._fail(e));
    }
    _close() { this._state = 'closed'; for (const w of this._waiting.splice(0)) w.resolve({ value: undefined, done: true }); if (this._reader) this._reader._end.resolve(); }
    _fail(reason) { if (this._state !== 'readable') return; this._state = 'errored'; this._error = reason; this._q.length = 0; this._total = 0; for (const w of this._waiting.splice(0)) w.reject(reason); if (this._reader) this._reader._end.reject(reason); }
    _cancel(reason) {
      this._disturbed = true; if (this._state === 'closed') return settled(); if (this._state === 'errored') return Promise.reject(this._error);
      this._q.length = 0; this._total = 0; this._close();
      try { return settled(this._source.cancel ? this._source.cancel(reason) : undefined).then(() => undefined); } catch (e) { return Promise.reject(e); }
    }
    cancel(reason) { return this.locked ? Promise.reject(new TypeError('The stream is locked.')) : this._cancel(reason); }
    getReader(options) { return options && options.mode === 'byob' ? new ReadableStreamBYOBReader(this) : new ReadableStreamDefaultReader(this); }
    tee() {
      const reader = this.getReader(), branches = [], reasons = [], gone = [false, false]; let reading = false, over, cancelled = new Promise((resolve) => { over = resolve; });
      const pull = () => {
        if (reading) return settled(); reading = true;
        return reader.read().then(({ value, done }) => { reading = false; for (const i of [0, 1]) if (!gone[i]) { if (done) branches[i]._c.close(); else branches[i]._c.enqueue(value); } }, (e) => { for (const b of branches) b._fail(e); });
      };
      for (const i of [0, 1]) branches.push(new ReadableStream({ pull, cancel(reason) { gone[i] = true; reasons[i] = reason; if (gone[0] && gone[1]) over(reader.cancel(reasons)); return cancelled; } }));
      return branches;
    }
    async pipeTo(target, { preventClose, preventAbort, preventCancel, signal } = {}) {
      const reader = this.getReader(), writer = target.getWriter(); let stop; const stopped = new Promise((_, reject) => { stop = () => reject(signal.reason); }); hushed(stopped);
      if (signal) { if (signal.aborted) stop(); else signal.addEventListener('abort', stop, { once: true }); }
      try {
        for (; ;) { await Promise.race([writer.ready, stopped]); const { value, done } = await Promise.race([reader.read(), stopped]); if (done) break; await Promise.race([writer.write(value), stopped]); }
        if (!preventClose) await writer.close();
      } catch (e) {
        if (!preventAbort && target._state !== 'errored') hushed(writer.abort(e)); if (!preventCancel && this._state === 'readable') hushed(reader.cancel(e)); throw e;
      } finally { if (signal) signal.removeEventListener('abort', stop); reader.releaseLock(); writer.releaseLock(); }
    }
    pipeThrough({ writable, readable }, options) { hushed(this.pipeTo(writable, options)); return readable; }
    async *values({ preventCancel } = {}) {
      const reader = this.getReader(); let over = false;
      try { for (; ;) { const { value, done } = await reader.read(); if (done) { over = true; return; } yield value; } } catch (e) { over = true; throw e; } finally { if (!over && !preventCancel) hushed(reader.cancel()); reader.releaseLock(); }
    }
    [Symbol.asyncIterator](options) { return this.values(options); }
    static from(list) { const it = list[Symbol.asyncIterator] ? list[Symbol.asyncIterator]() : list[Symbol.iterator](); return new ReadableStream({ async pull(c) { const { value, done } = await it.next(); if (done) c.close(); else c.enqueue(await value); }, cancel(r) { return it.return && it.return(r); } }, { highWaterMark: 0 }); }
  }
  class WritableStreamDefaultController { get signal() { return this._signal; } error(reason) { this._s._fail(reason); } }
  class WritableStreamDefaultWriter {
    constructor(stream) { if (stream._writer) throw new TypeError('The stream is locked.'); stream._writer = this; define(this, '_s', stream); }
    _stream() { if (!this._s) throw new TypeError('The writer was released.'); return this._s; }
    get closed() { return this._s ? this._s._closed : hushed(Promise.reject(new TypeError('The writer was released.'))); }
    get ready() { const s = this._s; return !s ? hushed(Promise.reject(new TypeError('The writer was released.'))) : s._ready(); }
    get desiredSize() { const s = this._stream(); return s._state === 'errored' ? null : s._state === 'closed' ? 0 : s._hwm - s._total; }
    async write(chunk) { return this._stream()._write(chunk); } async close() { return this._stream()._finish(); } async abort(reason) { return this._stream()._abort(reason); }
    releaseLock() { if (this._s) { this._s._writer = null; define(this, '_s', null); } }
  }
  class WritableStream {
    constructor(sink = {}, strategy) {
      sink = sink || {}; const { hwm, size } = sizes(strategy, 1); let ends; const closed = hushed(new Promise((resolve, reject) => { ends = { resolve, reject }; }));
      for (const [k, v] of Object.entries({ _sink: sink, _state: 'writable', _error: undefined, _hwm: hwm, _size: size, _total: 0, _writer: null, _closing: false, _ends: ends, _closed: closed, _waiting: [] })) define(this, k, v);
      const c = Object.create(WritableStreamDefaultController.prototype), aborter = new AbortController(); define(c, '_s', this); define(c, '_signal', aborter.signal); define(this, '_aborter', aborter); define(this, '_c', c);
      let started; try { started = settled(sink.start ? sink.start(c) : undefined); } catch (e) { this._fail(e); throw e; }
      define(this, '_tail', started.catch((e) => this._fail(e)));
    }
    get locked() { return !!this._writer; } getWriter() { return new WritableStreamDefaultWriter(this); }
    _ready() { if (this._state === 'errored') return hushed(Promise.reject(this._error)); if (this._state !== 'writable' || this._hwm - this._total > 0) return settled(); return new Promise((resolve, reject) => this._waiting.push({ resolve, reject })); }
    _fail(reason) { if (this._state !== 'writable') return; this._state = 'errored'; this._error = reason; this._ends.reject(reason); for (const w of this._waiting.splice(0)) w.reject(reason); }
    _write(chunk) {
      if (this._state === 'errored') return Promise.reject(this._error); if (this._state !== 'writable' || this._closing) return Promise.reject(new TypeError('The stream is closed.'));
      const size = this._size(chunk); this._total += size;
      const done = this._tail.then(async () => { if (this._state === 'errored') throw this._error; if (this._sink.write) await this._sink.write(chunk, this._c); }).then(() => { this._total -= size; if (this._hwm - this._total > 0) for (const w of this._waiting.splice(0)) w.resolve(); }, (e) => { this._fail(e); throw e; });
      this._tail = done.catch(() => { }); return done;
    }
    _finish() {
      if (this._state === 'errored') return Promise.reject(this._error); if (this._state !== 'writable' || this._closing) return Promise.reject(new TypeError('The stream is closed.')); this._closing = true;
      return this._tail.then(async () => { if (this._state === 'errored') throw this._error; if (this._sink.close) await this._sink.close(this._c); }).then(() => { this._state = 'closed'; this._ends.resolve(); for (const w of this._waiting.splice(0)) w.resolve(); }, (e) => { this._fail(e); throw e; });
    }
    async _abort(reason) { if (this._state !== 'writable') return; this._fail(reason); this._aborter.abort(reason); if (this._sink.abort) await this._sink.abort(reason); }
    close() { return this.locked ? Promise.reject(new TypeError('The stream is locked.')) : this._finish(); }
    abort(reason) { return this.locked ? Promise.reject(new TypeError('The stream is locked.')) : this._abort(reason); }
  }
  class TransformStreamDefaultController { get desiredSize() { return this._r._c.desiredSize; } enqueue(chunk) { this._r._c.enqueue(chunk); } error(reason) { this._r._fail(reason); this._w._fail(reason); } terminate() { if (this._r._state === 'readable' && !this._r._closing) this._r._c.close(); this._w._fail(new TypeError('The stream was terminated.')); } }
  class TransformStream {
    constructor(transformer = {}, into, out) {
      transformer = transformer || {}; const c = Object.create(TransformStreamDefaultController.prototype); let wanted, want;
      const reset = () => { wanted = new Promise((resolve) => { want = resolve; }); }; reset();
      const start = settled().then(() => transformer.start ? transformer.start(c) : undefined), room = () => this.readable._waiting.length || this.readable._hwm - this.readable._total > 0;
      define(this, 'readable', new ReadableStream({ pull() { want(); }, cancel: async (reason) => { want(); this.writable._fail(reason); if (transformer.cancel) await transformer.cancel(reason); } }, { highWaterMark: 0, ...out }));
      define(this, 'writable', new WritableStream({
        start: () => start,
        write: async (chunk) => {
          while (!room() && this.readable._state === 'readable') { reset(); await wanted; }
          try { if (transformer.transform) await transformer.transform(chunk, c); else c.enqueue(chunk); } catch (e) { this.readable._fail(e); throw e; }
        },
        close: async () => { try { if (transformer.flush) await transformer.flush(c); } catch (e) { this.readable._fail(e); throw e; } if (this.readable._state === 'readable' && !this.readable._closing) this.readable._c.close(); },
        abort: async (reason) => { this.readable._fail(reason); if (transformer.cancel) await transformer.cancel(reason); },
      }, into));
      define(c, '_r', this.readable); define(c, '_w', this.writable); hushed(start.catch((e) => c.error(e)));
    }
  }
  class TextDecoderStream { constructor(label, options) { const decoder = new TextDecoder(label, options), t = new TransformStream({ transform(chunk, c) { const text = decoder.decode(chunk, { stream: true }); if (text) c.enqueue(text); }, flush(c) { const text = decoder.decode(); if (text) c.enqueue(text); } }); define(this, 'readable', t.readable); define(this, 'writable', t.writable); this.encoding = decoder.encoding; } }
  class TextEncoderStream { constructor() { const t = new TransformStream({ transform(chunk, c) { const bytes = encoder.encode(String(chunk)); if (bytes.length) c.enqueue(bytes); } }); define(this, 'readable', t.readable); define(this, 'writable', t.writable); this.encoding = 'utf-8'; } }
  class CountQueuingStrategy { constructor({ highWaterMark }) { this.highWaterMark = highWaterMark; } size() { return 1; } }
  class ByteLengthQueuingStrategy { constructor({ highWaterMark }) { this.highWaterMark = highWaterMark; } size(chunk) { return chunk.byteLength; } }
  const streamOf = (bytes) => new ReadableStream({ type: 'bytes', start(c) { if (bytes.length) c.enqueue(bytes); c.close(); } });
  const join = (chunks) => { const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0)); let at = 0; for (const c of chunks) { out.set(c, at); at += c.length; } return out; };
  const packBody = (body, headers) => {
    const type = (t) => { if (!headers.has('content-type')) headers.set('content-type', t); };
    if (body === null || body === undefined) return null;
    if (body instanceof URLSearchParams) { type('application/x-www-form-urlencoded;charset=UTF-8'); return encoder.encode(body); }
    if (body instanceof Blob) { if (body.type) type(body.type); return body._b; }
    if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return bytesOf(body).slice();
    if (body instanceof FormData) {
      const boundary = '----wavelength' + crypto.randomUUID().replace(/-/g, ''), quote = (s) => s.replace(/"/g, '%22').replace(/\r?\n|\r/g, '%0D%0A'), parts = [];
      for (const [n, v] of body) { parts.push(`--${boundary}\r\nContent-Disposition: form-data; name="${quote(n)}"` + (v instanceof Blob ? `; filename="${quote(v instanceof File ? v.name : 'blob')}"\r\nContent-Type: ${v.type || 'application/octet-stream'}` : '') + '\r\n\r\n', v, '\r\n'); }
      parts.push(`--${boundary}--\r\n`); type('multipart/form-data; boundary=' + boundary); return new Blob(parts)._b;
    }
    type('text/plain;charset=UTF-8'); return encoder.encode(body);
  };
  const fillBody = (self, body) => { const stream = body instanceof ReadableStream ? body : null; define(self, '_bytes', stream ? null : packBody(body, self.headers)); define(self, '_stream', stream); define(self, '_used', false); };
  const bodyMixin = {
    get body() { return this._stream || (this._bytes === null ? null : this._stream = streamOf(this._bytes)); },
    get bodyUsed() { return this._used || !!this._stream && this._stream._disturbed; },
    async bytes() {
      if (this.bodyUsed || this._stream && this._stream.locked) throw new TypeError('body stream already read');
      if (!this._stream) { this._used = this._bytes !== null; return (this._bytes || new Uint8Array()).slice(); }
      const reader = this._stream.getReader(), chunks = []; for (; ;) { const { value, done } = await reader.read(); if (done) return join(chunks); if (!ArrayBuffer.isView(value)) throw new TypeError('The stream has something else than bytes.'); chunks.push(bytesOf(value)); }
    },
    async arrayBuffer() { return (await this.bytes()).buffer; },
    async text() { return new TextDecoder().decode(await this.bytes()); }, async json() { return JSON.parse(await this.text()); },
    async blob() { return new Blob([await this.bytes()], { type: this.headers.get('content-type') || '' }); },
    async formData() { const f = new FormData(); for (const [n, v] of new URLSearchParams(await this.text())) f.append(n, v); return f; },
  };
  class Response {
    constructor(body = null, init = {}) { this.status = init.status ?? 200; this.statusText = init.statusText ?? ''; this.headers = new Headers(init.headers); this.type = 'default'; this.url = ''; this.redirected = false; fillBody(this, body); }
    get ok() { return this.status >= 200 && this.status < 300; }
    clone() { if (this.bodyUsed || this._stream && this._stream.locked) throw new TypeError('body stream already read'); let other = this._bytes; if (this._stream) [this._stream, other] = this._stream.tee(); const r = new Response(other, { status: this.status, statusText: this.statusText, headers: this.headers }); r.url = this.url; r.type = this.type; return r; }
    static json(data, init = {}) { return new Response(JSON.stringify(data), { ...init, headers: { 'content-type': 'application/json', ...init.headers } }); } static error() { const r = new Response(); r.status = 0; r.type = 'error'; return r; }
    static redirect(url, status = 302) { return new Response(null, { status, headers: { location: url } }); }
  }
  class Request {
    constructor(input, init = {}) {
      const from = input instanceof Request ? input : null;
      this.url = from ? from.url : new URL(input, document.baseURI).href; this.method = String(init.method || (from ? from.method : 'GET')); if (/^(get|head|post|put|delete|options|patch)$/i.test(this.method)) this.method = this.method.toUpperCase();
      this.headers = new Headers(init.headers || (from ? from.headers : undefined)); this.signal = init.signal || (from ? from.signal : new AbortSignal()); this.mode = init.mode || 'cors'; this.credentials = init.credentials || 'same-origin'; this.cache = init.cache || 'default'; this.redirect = init.redirect || 'follow'; this.referrer = ''; this.integrity = ''; this.keepalive = !!init.keepalive;
      fillBody(this, init.body !== undefined && init.body !== null ? init.body : from ? from._stream || from._bytes : null);
    }
    clone() { if (this.bodyUsed) throw new TypeError('body stream already read'); if (!this._stream) return new Request(this); const [a, b] = this._stream.tee(); this._stream = a; return new Request(this, { body: b }); }
  }
  mix(Response.prototype, bodyMixin); mix(Request.prototype, bodyMixin);
  let fetchId = 0; const fetches = new Map();
  // Sends a request. The page is not waiting for one in the `background`, which may never end.
  const send = async (request, background) => {
    if (request.signal.aborted) throw request.signal.reason;
    const local = localBytes(request.url);
    if (local) { const type = request.url.startsWith('blob:') ? blobs.get(request.url).type : request.url.slice(5, request.url.indexOf(',')).replace(/;\s*base64\s*$/i, '') || 'text/plain;charset=US-ASCII'; const response = new Response(local, { headers: { 'content-type': type } }); response.url = request.url; return response; }
    if (!/^https?:/.test(request.url)) throw new TypeError('Failed to fetch');
    const body = request._stream ? await request.bytes() : request._bytes;
    return new Promise((resolve, reject) => {
      const id = ++fetchId, entry = { resolve, reject, stream: null, method: request.method }; fetches.set(id, entry);
      request.signal.addEventListener('abort', () => { if (!fetches.delete(id)) return; native.fetchStop(id); if (entry.stream) entry.stream.error(request.signal.reason); else reject(request.signal.reason); }, { once: true });
      native.fetch(id, request.method, request.url, [...request.headers].flat(), body, request.credentials, !!background);
    });
  };
  const fetch = (input, init) => { try { return send(new Request(input, init)); } catch (e) { return Promise.reject(e); } };
  class XMLHttpRequest extends EventTarget {
    constructor() { super(); this.readyState = 0; this.status = 0; this.statusText = ''; this.responseText = ''; this.response = ''; this.responseType = ''; this.responseURL = ''; this.timeout = 0; this.withCredentials = false; this.upload = new EventTarget(); }
    open(method, url, later = true) { this._m = method; this._u = url; this._now = !later; this._h = new Headers(); this._state(1); }
    setRequestHeader(n, v) { this._h.append(n, v); } overrideMimeType() { }
    getResponseHeader(n) { return this._r ? this._r.headers.get(n) : null; } getAllResponseHeaders() { return this._r ? [...this._r.headers].map(([n, v]) => `${n}: ${v}\r\n`).join('') : ''; }
    _state(n) { this.readyState = n; this.dispatchEvent(new Event('readystatechange')); }
    abort() { if (this._c) this._c.abort(); }
    _sendNow(body) {
      const request = new Request(this._u, { method: this._m, headers: this._h, body: /^(get|head)$/i.test(this._m) ? null : body, credentials: this.withCredentials ? 'include' : 'same-origin' });
      const bytes = native.requestNow(0, request.method, request.url, [...request.headers].flat(), request._bytes, request.credentials); this.readyState = 4;
      if (!bytes) throw new DOMException('The request failed.', 'NetworkError');
      const length = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true), lines = new TextDecoder().decode(bytes.subarray(4, 4 + length)).split('\n'), pairs = []; for (let i = 2; i < lines.length; i += 2) if (!/^set-cookie/.test(lines[i])) pairs.push([lines[i], lines[i + 1]]);
      this.status = +lines[0]; this.responseURL = lines[1]; this._r = { headers: new Headers(pairs) }; const data = bytes.slice(4 + length);
      if (this.responseType === 'arraybuffer') this.response = data.buffer; else { this.responseText = new TextDecoder().decode(data); this.response = this.responseText; }
      this._state(4); for (const type of ['load', 'loadend']) this.dispatchEvent(new ProgressEvent(type));
    }
    send(body = null) {
      if (this._now) { this._sendNow(body); return; }
      this._c = new AbortController(); let late = false; const progress = (target, type, loaded = 0, total = 0) => target.dispatchEvent(new ProgressEvent(type, { loaded, total, lengthComputable: total > 0 })), end = (type, ...sizes) => { progress(this, type, ...sizes); progress(this, 'loadend', ...sizes); };
      progress(this, 'loadstart'); if (this.timeout > 0) addTimer(() => { if (this.readyState < 4) { late = true; this._c.abort(); } }, this.timeout, false, []);
      const request = new Request(this._u, { method: this._m, headers: this._h, body: /^(get|head)$/i.test(this._m) ? null : body, credentials: this.withCredentials ? 'include' : 'same-origin', signal: this._c.signal }), sent = request._bytes ? request._bytes.length : 0;
      if (sent) progress(this.upload, 'loadstart', 0, sent);
      send(request).then(async (r) => {
        if (sent) for (const type of ['progress', 'load', 'loadend']) progress(this.upload, type, sent, sent);
        this._r = r; this.status = r.status; this.responseURL = r.url; this._state(2);
        const t = this.responseType, texts = t === '' || t === 'text', decoder = new TextDecoder(), total = +r.headers.get('content-length') || 0, chunks = []; let loaded = 0;
        if (r.body) for (const reader = r.body.getReader(); ;) {
          const { value, done } = await reader.read(); if (done) break; chunks.push(value); loaded += value.length;
          if (texts) { this.responseText += decoder.decode(value, { stream: true }); this.response = this.responseText; }
          this._state(3); progress(this, 'progress', loaded, total);
        }
        const bytes = texts ? null : join(chunks);
        if (texts) { this.responseText += decoder.decode(); this.response = this.responseText; } else if (t === 'arraybuffer') this.response = bytes.buffer; else if (t === 'blob') this.response = new Blob([bytes], { type: r.headers.get('content-type') || '' }); else { try { this.response = t === 'json' ? JSON.parse(new TextDecoder().decode(bytes)) : null; } catch (_) { this.response = null; } }
        this._state(4); end('load', loaded, total);
      }).catch((e) => { this.status = 0; this._state(4); end(late ? 'timeout' : e && e.name === 'AbortError' ? 'abort' : 'error'); });
    }
  }
  Object.assign(XMLHttpRequest, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });
  addHandlers(XMLHttpRequest.prototype, ['readystatechange', 'load', 'error', 'abort', 'loadend', 'loadstart', 'progress', 'timeout']);
  let socketId = 0; const sockets = new Map();
  class WebSocket extends EventTarget {
    constructor(url, protocols = []) {
      super();
      let parsed; try { parsed = new URL(url, document.baseURI); } catch (_) { throw new DOMException(`The URL '${url}' is invalid.`, 'SyntaxError'); }
      if (parsed.protocol === 'http:') parsed.protocol = 'ws:'; if (parsed.protocol === 'https:') parsed.protocol = 'wss:';
      if (!/^wss?:$/.test(parsed.protocol) || parsed.hash) throw new DOMException(`The URL '${url}' is invalid.`, 'SyntaxError');
      const list = [].concat(protocols).map(String);
      if (new Set(list).size !== list.length || list.some((p) => !/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(p))) throw new DOMException('A subprotocol is invalid.', 'SyntaxError');
      define(this, '_id', ++socketId); define(this, '_state', 0); define(this, '_protocol', '');
      define(this, '_url', parsed.href); this.binaryType = 'blob';
      sockets.set(this._id, this);
      if (!native.socketOpen(this._id, parsed.href, list)) addTimer(() => socketClosed(this._id, 1006, '', false), 0, false, []);
    }
    get url() { return this._url; } get readyState() { return this._state; } get protocol() { return this._protocol; } get extensions() { return ''; } get bufferedAmount() { return 0; }
    send(data) {
      if (this._state === 0) throw new DOMException('Still in CONNECTING state.', 'InvalidStateError');
      if (this._state !== 1) return;
      if (data instanceof Blob) native.socketSend(this._id, data._b);
      else if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) native.socketSend(this._id, bytesOf(data).slice());
      else native.socketSend(this._id, String(data).toWellFormed());
    }
    close(code, reason = '') {
      if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) throw new DOMException(`The close code ${code} is not allowed.`, 'InvalidAccessError');
      if (encoder.encode(reason).length > 123) throw new DOMException('The reason is too long.', 'SyntaxError');
      if (this._state >= 2) return;
      const connecting = this._state === 0; this._state = 2;
      if (connecting) { native.socketDrop(this._id); addTimer(() => socketClosed(this._id, 1006, '', false), 0, false, []); return; }
      native.socketClose(this._id, code || 0, String(reason));
      // A server that never answers is not waited for.
      addTimer(() => { if (sockets.has(this._id)) { native.socketDrop(this._id); socketClosed(this._id, 1006, '', false); } }, 5000, false, []);
    }
  }
  const socketClosed = (id, code, reason, wasClean) => {
    const socket = sockets.get(id); if (!socket) return; sockets.delete(id); socket._state = 3;
    if (!wasClean) socket.dispatchEvent(new Event('error'));
    socket.dispatchEvent(new CloseEvent('close', { code, reason, wasClean }));
  };
  for (const [name, value] of [['CONNECTING', 0], ['OPEN', 1], ['CLOSING', 2], ['CLOSED', 3]]) { define(WebSocket, name, value); define(WebSocket.prototype, name, value); }
  addHandlers(WebSocket.prototype, ['open', 'message', 'error', 'close']);
  class EventSource extends EventTarget {
    constructor(url, init = {}) {
      super(); let parsed; try { parsed = new URL(url, document.baseURI).href; } catch (_) { throw new DOMException(`The URL '${url}' is invalid.`, 'SyntaxError'); }
      for (const [k, v] of Object.entries({ _url: parsed, _state: 0, _last: '', _wait: 3000, _with: !!(init && init.withCredentials), _c: null, _timer: 0 })) define(this, k, v);
      this._go();
    }
    get url() { return this._url; } get readyState() { return this._state; } get withCredentials() { return this._with; }
    close() { this._state = 2; timers.delete(this._timer); if (this._c) this._c.abort(); }
    _end() { if (this._state === 2) return; this._state = 2; this._c.abort(); this.dispatchEvent(new Event('error')); }
    // The connection was lost, and is made again after a while.
    _again() { if (this._state === 2) return; this._state = 0; this.dispatchEvent(new Event('error')); if (this._state === 0) this._timer = addTimer(() => this._go(), this._wait, false, []); }
    async _go() {
      const c = this._c = new AbortController(), headers = { accept: 'text/event-stream', 'cache-control': 'no-cache' }; if (this._last) headers['last-event-id'] = this._last;
      try {
        const r = await send(new Request(this._url, { headers, credentials: this._with ? 'include' : 'same-origin', signal: c.signal }), true);
        if (r.status !== 200 || !/^text\/event-stream\s*(;|$)/i.test(r.headers.get('content-type') || '') || !r.body) { this._end(); return; }
        if (this._state === 2) return; this._state = 1; this.dispatchEvent(new Event('open'));
        const decoder = new TextDecoder(), reader = r.body.getReader(), origin = new URL(r.url || this._url).origin; let rest = '', first = true, data = [], type = '', id = this._last;
        for (; ;) {
          const { value, done } = await reader.read(); if (done) break;
          rest += decoder.decode(value, { stream: true }); if (first && rest) { first = false; if (rest.charCodeAt(0) === 0xFEFF) rest = rest.slice(1); }
          for (; ;) {
            const end = /\r\n|\n|\r/.exec(rest); if (!end || end[0] === '\r' && end.index + 1 === rest.length) break;
            const line = rest.slice(0, end.index); rest = rest.slice(end.index + end[0].length);
            if (this._state === 2) return;
            if (!line) { this._last = id; if (data.length) this.dispatchEvent(new MessageEvent(type || 'message', { data: data.join('\n'), lastEventId: id, origin })); data = []; type = ''; continue; }
            const colon = line.indexOf(':'); if (colon === 0) continue;
            const name = colon < 0 ? line : line.slice(0, colon); let text = colon < 0 ? '' : line.slice(colon + 1); if (text[0] === ' ') text = text.slice(1);
            if (name === 'data') data.push(text); else if (name === 'event') type = text; else if (name === 'id') { if (!text.includes('\0')) id = text; } else if (name === 'retry' && /^\d+$/.test(text)) this._wait = +text;
          }
        }
        this._again();
      } catch (_) { if (!c.signal.aborted) this._again(); }
    }
  }
  for (const [name, value] of [['CONNECTING', 0], ['OPEN', 1], ['CLOSED', 2]]) { define(EventSource, name, value); define(EventSource.prototype, name, value); }
  addHandlers(EventSource.prototype, ['open', 'message', 'error']);

  // ---- Storage, location, history ----
  const areas = new WeakMap();
  const areaOf = (self) => { const area = areas.get(self); if (area === undefined) throw new TypeError('Illegal invocation'); return area; };
  class Storage {
    get length() { return native.storageKeys(areaOf(this)).length; }
    key(i) { return native.storageKeys(areaOf(this))[i] ?? null; }
    getItem(k) { return native.storageGet(areaOf(this), String(k)); }
    setItem(k, v) { if (!native.storageSet(areaOf(this), String(k), String(v))) throw new DOMException('The quota has been exceeded.', 'QuotaExceededError'); }
    removeItem(k) { native.storageRemove(areaOf(this), String(k)); }
    clear() { native.storageRemove(areaOf(this)); }
  }
  const storage = (local) => {
    const target = new Storage(); areas.set(target, local);
    const own = (n) => typeof n === 'string' && !(n in Storage.prototype);
    return new Proxy(target, {
      get(t, n) { if (!own(n)) { const v = Reflect.get(t, n, t); return typeof v === 'function' ? v.bind(t) : v; } return t.getItem(n) ?? undefined; },
      set(t, n, v) { t.setItem(n, v); return true; }, has: (t, n) => !own(n) || t.getItem(n) !== null, deleteProperty(t, n) { t.removeItem(n); return true; }, ownKeys: () => native.storageKeys(local),
      getOwnPropertyDescriptor: (t, n) => own(n) && t.getItem(n) !== null ? { value: t.getItem(n), writable: true, enumerable: true, configurable: true } : undefined,
      defineProperty(t, n, d) { t.setItem(n, d.value); return true; },
    });
  };
  const localArea = storage(true), sessionArea = storage(false);
  const here = () => { try { return new URL(native.url()); } catch (_) { return new URL('about:blank'); } };
  const go = (value) => {
    const target = new URL(value, document.baseURI), old = here();
    if (target.href.split('#')[0] === old.href.split('#')[0] && target.hash) { if (target.hash !== old.hash) { entries.splice(position + 1); entries.push({ state: null, url: target.href }); position++; native.setUrl(target.href); addTimer(() => windowTarget.dispatchEvent(new HashChangeEvent('hashchange', { oldURL: old.href, newURL: target.href })), 0, false, []); } const id = target.hash.slice(1), e = id && document.getElementById(id); if (e) e.scrollIntoView(); } else native.navigate(target.href);
  };
  class Location { assign(v) { go(v); } replace(v) { go(v); } reload() { native.navigate(native.url()); } get href() { return here().href; } set href(v) { go(v); } toString() { return this.href; } get ancestorOrigins() { return []; } }
  for (const part of ['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) Object.defineProperty(Location.prototype, part, { get() { return here()[part]; }, set(v) { const u = here(); u[part] = v; go(u.href); } });
  Object.defineProperty(Location.prototype, 'origin', { get() { return here().origin; } });
  const location = new Location();
  const entries = [{ state: null, url: native.url() }]; let position = 0;
  const travel = (delta) => { const to = position + delta; if (!entries[to] || !delta) return; position = to; native.setUrl(entries[to].url); addTimer(() => windowTarget.dispatchEvent(new PopStateEvent('popstate', { state: entries[to].state })), 0, false, []); };
  class History {
    get length() { return entries.length; } get state() { return entries[position].state; } get scrollRestoration() { return 'auto'; } set scrollRestoration(_) { }
    pushState(state, _, url) { const next = url === undefined || url === null ? native.url() : new URL(url, document.baseURI).href; if (native.setUrl(next) === false) throw new DOMException('The URL cannot be used by pushState.', 'SecurityError'); entries.splice(position + 1); entries.push({ state: structuredClone(state), url: next }); position++; }
    replaceState(state, _, url) { const next = url === undefined || url === null ? native.url() : new URL(url, document.baseURI).href; if (native.setUrl(next) === false) throw new DOMException('The URL cannot be used by replaceState.', 'SecurityError'); entries[position] = { state: structuredClone(state), url: next }; }
    back() { addTimer(() => travel(-1), 0, false, []); } forward() { addTimer(() => travel(1), 0, false, []); } go(n = 0) { addTimer(() => travel(n), 0, false, []); }
  }
  const history = new History();
  const structuredClone = (value) => {
    const seen = new Map();
    const copy = (v) => {
      if (typeof v === 'function' || typeof v === 'symbol' || v instanceof Node) throw new DOMException(`${String(v)} could not be cloned.`, 'DataCloneError');
      if (v === null || typeof v !== 'object') return v; if (seen.has(v)) return seen.get(v);
      let out; const keep = (o) => { seen.set(v, o); return o; };
      if (v instanceof Date) return keep(new Date(v)); if (v instanceof RegExp) return keep(new RegExp(v)); if (v instanceof ArrayBuffer) return keep(v.slice(0));
      if (ArrayBuffer.isView(v)) return keep(v.slice ? v.slice() : new v.constructor(v.buffer.slice(0)));
      if (v instanceof Map) { out = keep(new Map()); for (const [k, x] of v) out.set(copy(k), copy(x)); return out; } if (v instanceof Set) { out = keep(new Set()); for (const x of v) out.add(copy(x)); return out; }
      if (v instanceof Error) { out = keep(new v.constructor(v.message)); return out; }
      out = keep(Array.isArray(v) ? [] : {}); for (const k of Object.keys(v)) out[k] = copy(v[k]); return out;
    };
    return copy(value);
  };

  // ---- Frames ----
  // Values as text, for pages that share no objects.
  const toBase64 = (bytes) => { let text = ''; for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000)); return btoa(text); };
  const fromBase64 = (text) => { const raw = atob(text), out = new Uint8Array(raw.length); for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i); return out; };
  const pack = (value) => {
    const seen = new Map(), bytes = (v) => toBase64(new Uint8Array(v.buffer || v, v.byteOffset || 0, v.byteLength));
    const write = (v) => {
      if (v === undefined) return { u: 1 }; if (v === null || typeof v === 'string' || typeof v === 'boolean') return v;
      if (typeof v === 'number') return Number.isFinite(v) && !Object.is(v, -0) ? v : { n: String(Object.is(v, -0) ? '-0' : v) }; if (typeof v === 'bigint') return { i: String(v) };
      if (typeof v === 'function' || typeof v === 'symbol' || v instanceof Node) throw new DOMException(`${String(v)} could not be cloned.`, 'DataCloneError');
      if (seen.has(v)) return { r: seen.get(v) }; const id = seen.size; seen.set(v, id);
      if (v instanceof Date) return { d: +v, k: id }; if (v instanceof RegExp) return { x: [v.source, v.flags], k: id };
      if (v instanceof ArrayBuffer) return { b: bytes(v), k: id }; if (ArrayBuffer.isView(v)) return { t: v.constructor.name, b: bytes(v), k: id };
      if (v instanceof Map) return { m: [...v].map(([a, b]) => [write(a), write(b)]), k: id }; if (v instanceof Set) return { s: [...v].map(write), k: id };
      if (v instanceof Error) return { e: [v.name, v.message, v.stack], k: id };
      if (v instanceof Blob) return { bl: [v.type, toBase64(v._b), v instanceof File ? v.name : null, v.lastModified || 0], k: id };
      if (Array.isArray(v)) return { a: v.map(write), k: id };
      return { o: Object.keys(v).map((key) => [key, write(v[key])]), k: id };
    };
    return JSON.stringify(write(value));
  };
  const unpack = (text) => {
    const seen = new Map(), keep = (p, v) => { seen.set(p.k, v); return v; };
    const read = (p) => {
      if (p === null || typeof p !== 'object') return p; if (p.u) return undefined; if ('n' in p) return Number(p.n); if ('i' in p) return BigInt(p.i); if ('r' in p) return seen.get(p.r);
      if ('d' in p) return keep(p, new Date(p.d)); if ('x' in p) return keep(p, new RegExp(...p.x));
      if ('bl' in p) { const [type, data, name, lastModified] = p.bl, raw = fromBase64(data); return keep(p, name === null ? new Blob([raw], { type }) : new File([raw], name, { type, lastModified })); }
      if ('b' in p) { const raw = typeof p.b === 'string' ? fromBase64(p.b) : new Uint8Array(p.b); return keep(p, !p.t ? raw.buffer : p.t === 'DataView' ? new DataView(raw.buffer) : new (globalThis[p.t] || Uint8Array)(raw.buffer)); }
      if ('m' in p) { const out = keep(p, new Map()); for (const [a, b] of p.m) out.set(read(a), read(b)); return out; } if ('s' in p) { const out = keep(p, new Set()); for (const x of p.s) out.add(read(x)); return out; }
      if ('e' in p) { const e = new (globalThis[p.e[0]] || Error)(p.e[1]); e.stack = p.e[2]; return keep(p, e); }
      if ('a' in p) { const out = keep(p, []); for (const x of p.a) out.push(read(x)); return out; }
      const out = keep(p, {}); for (const [key, x] of p.o) Object.defineProperty(out, key, { value: read(x), writable: true, enumerable: true, configurable: true }); return out;
    };
    return read(JSON.parse(text));
  };

  // ---- IndexedDB ----
  // Keys are written so that their order as text is the order of the standard: numbers, dates,
  // strings, binary and arrays, each marked by a first letter.
  const keyText = (key, seen = new Set()) => {
    const number = (n) => { const view = new DataView(new ArrayBuffer(8)); view.setFloat64(0, n); const b = new Uint8Array(view.buffer); if (b[0] & 0x80) for (let i = 0; i < 8; i++) b[i] ^= 0xff; else b[0] |= 0x80; return String.fromCharCode(...b); };
    const units = (list) => { let out = ''; for (const u of list) out += u < 0x7f ? String.fromCharCode(u + 1) : u < 0x3fff + 0x7f ? String.fromCharCode(0x80 | (u - 0x7f) >> 8, (u - 0x7f) & 0xff) : String.fromCharCode(0xc0 | u >> 10, (u >> 2) & 0xff, (u & 3) << 6); return out + '\0'; };
    if (typeof key === 'number' && !Number.isNaN(key)) return '\x10' + number(key);
    if (key instanceof Date && !Number.isNaN(+key)) return '\x20' + number(+key);
    if (typeof key === 'string') { const list = []; for (let i = 0; i < key.length; i++) list.push(key.charCodeAt(i)); return '\x30' + units(list); }
    if (key instanceof ArrayBuffer || ArrayBuffer.isView(key)) return '\x40' + units(bytesOf(key));
    if (Array.isArray(key) && !seen.has(key)) { seen.add(key); let out = '\x50'; for (let i = 0; i < key.length; i++) { const part = keyText(key[i], seen); if (part === null) return null; out += part; } seen.delete(key); return out + '\0'; }
    return null;
  };
  const keyOf = (text) => {
    let at = 0;
    const number = () => { const b = new Uint8Array(8); for (let i = 0; i < 8; i++) b[i] = text.charCodeAt(at++); if (b[0] & 0x80) b[0] &= 0x7f; else for (let i = 0; i < 8; i++) b[i] ^= 0xff; return new DataView(b.buffer).getFloat64(0); };
    const units = () => { const out = []; for (; ;) { const c = text.charCodeAt(at++); if (!c) return out; if (c < 0x80) out.push(c - 1); else if (c < 0xc0) out.push(((c & 0x3f) << 8 | text.charCodeAt(at++)) + 0x7f); else { const b = text.charCodeAt(at++), d = text.charCodeAt(at++); out.push((c & 0x3f) << 10 | b << 2 | d >> 6); } } };
    const read = () => {
      const tag = text.charCodeAt(at++);
      if (tag === 0x10) return number(); if (tag === 0x20) return new Date(number());
      if (tag === 0x30) return String.fromCharCode(...units()); if (tag === 0x40) return new Uint8Array(units()).buffer;
      const list = []; while (text.charCodeAt(at)) list.push(read()); at++; return list;
    };
    return read();
  };
  const dataError = (what) => new DOMException(what, 'DataError');
  const validKey = (key) => { const text = keyText(key); if (text === null) throw dataError('The parameter is not a valid key.'); return text; };
  const atPath = (value, path) => {
    if (Array.isArray(path)) return path.map((one) => atPath(value, one));
    if (path === '') return value;
    for (const part of path.split('.')) { if (value === null || value === undefined || typeof value !== 'object' && typeof value !== 'string') return undefined; value = part === 'length' && (typeof value === 'string' || Array.isArray(value)) ? value.length : value[part]; }
    return value;
  };
  class IDBKeyRange {
    constructor(lower, upper, lowerOpen, upperOpen) { this.lower = lower; this.upper = upper; this.lowerOpen = !!lowerOpen; this.upperOpen = !!upperOpen; }
    _texts() { return [this.lower === undefined ? null : keyText(this.lower), this.upper === undefined ? null : keyText(this.upper)]; }
    includes(key) { const t = validKey(key), [l, u] = this._texts(); return (l === null || t > l || !this.lowerOpen && t === l) && (u === null || t < u || !this.upperOpen && t === u); }
    static only(v) { validKey(v); return new IDBKeyRange(v, v, false, false); }
    static lowerBound(v, open) { validKey(v); return new IDBKeyRange(v, undefined, open, true); }
    static upperBound(v, open) { validKey(v); return new IDBKeyRange(undefined, v, true, open); }
    static bound(l, u, lo, uo) { const a = validKey(l), b = validKey(u); if (a > b || a === b && (lo || uo)) throw dataError('The lower bound is greater than the upper bound.'); return new IDBKeyRange(l, u, lo, uo); }
  }
  // A range as the store reads it: low, high, and whether each is left out.
  const rangeOf = (query) => {
    if (query === undefined || query === null) return [null, null, false, false];
    if (query instanceof IDBKeyRange) { const [l, u] = query._texts(); return [l, u, query.lowerOpen, query.upperOpen]; }
    const t = validKey(query); return [t, t, false, false];
  };
  class DOMStringList extends Array { contains(name) { return this.includes(name); } item(i) { return this[i] ?? null; } }
  const names = (object) => DOMStringList.from(Object.keys(object).sort());
  class IDBRequest extends EventTarget {
    constructor(source, transaction) { super(); define(this, '_result', undefined); define(this, '_error', null); this.source = source; this.transaction = transaction; this.readyState = 'pending'; }
    get result() { if (this.readyState !== 'done') throw new DOMException('The request has not finished.', 'InvalidStateError'); return this._result; }
    get error() { if (this.readyState !== 'done') throw new DOMException('The request has not finished.', 'InvalidStateError'); return this._error; }
  }
  addHandlers(IDBRequest.prototype, ['success', 'error']);
  class IDBOpenDBRequest extends IDBRequest { }
  addHandlers(IDBOpenDBRequest.prototype, ['blocked', 'upgradeneeded']);
  const IDBVersionChangeEvent = eventClass(Event, { oldVersion: 0, newVersion: null });
  // Fires an event at a request and those around it. Returns whether nobody prevented it.
  const fire = (target, event, around = []) => {
    define(event, '_around', around);
    let go = target.dispatchEvent(event);
    if (event.bubbles) for (const outer of around) if (!event._stopped) go = outer.dispatchEvent(event) && go;
    return go;
  };
  class IDBTransaction extends EventTarget {
    constructor(db, stores, mode) {
      super(); this.db = db; this.mode = mode; this.error = null; this.durability = 'default';
      for (const [k, v] of Object.entries({ _stores: stores, _queue: [], _state: 'waiting', _id: 0, _meta: null, _handles: new Map(), _active: false })) define(this, k, v);
    }
    get objectStoreNames() { return DOMStringList.from([...this._stores].sort()); }
    objectStore(name) {
      if (this._state === 'finished') throw new DOMException('The transaction has finished.', 'InvalidStateError');
      if (!this._stores.includes(name) || !this._schema().stores[name]) throw new DOMException(`No objectStore named ${name} in this transaction.`, 'NotFoundError');
      let handle = this._handles.get(name); if (!handle) this._handles.set(name, handle = new IDBObjectStore(this, name)); return handle;
    }
    _schema() { return this._meta || this.db._meta; }
    _request(source, work, request = new IDBRequest(source, this)) {
      if (this._state === 'finished' || !this._active && this._state !== 'waiting') throw new DOMException('The transaction is not active.', 'TransactionInactiveError');
      request.readyState = 'pending'; this._queue.push([request, work]); this._wake(); return request;
    }
    _wake() { if (this._state === 'running' && !this._timer) define(this, '_timer', addTimer(() => { this._timer = 0; this._step(); }, 0, false, [])); }
    _start() {
      this._id = native.idbBegin(this.db.name); this._state = 'running';
      if (this.mode !== 'readonly') { const meta = native.idbMetaIn(this._id); if (meta) this._meta = JSON.parse(meta); }
      this._active = true; this._wake();
    }
    _step() {
      if (this._state !== 'running') return;
      // What the last handlers and the promises after them asked for is in; nothing more can be.
      this._active = false;
      const next = this._queue.shift();
      if (!next) { this._finish(); return; }
      const [request, work] = next; let failed = null;
      try { request._result = work(); } catch (e) { failed = e; }
      request.readyState = 'done'; this._active = true;
      if (failed) {
        request._error = failed; request._result = undefined; this.error = this.error;
        const go = fire(request, new Event('error', { bubbles: true, cancelable: true }), [this, this.db]);
        if (go && this._state === 'running') this._abort(failed);
      } else {
        try { fire(request, new Event('success')); } catch (e) { report(e); this._abort(new DOMException('A handler failed.', 'AbortError')); }
      }
      // Until the next step, what the handlers and the promises after them ask for goes in.
      this._wake();
    }
    _finish() {
      if (this._state !== 'running') return; this._state = 'finished';
      if (this._meta && this.mode !== 'readonly') native.idbSetMeta(this._id, JSON.stringify(this._meta));
      native.idbCommit(this._id); if (this._meta) this.db._meta = this._meta;
      this.db._done(this); addTimer(() => fire(this, new Event('complete')), 0, false, []);
    }
    _abort(error) {
      if (this._state === 'finished') return; const was = this._state; this._state = 'finished'; if (this._id) native.idbAbort(this._id);
      this.error = error || null;
      const failed = new DOMException('The transaction was aborted.', 'AbortError');
      for (const [request] of this._queue.splice(0)) { request.readyState = 'done'; request._error = failed; request._result = undefined; fire(request, new Event('error', { bubbles: true, cancelable: true }), [this, this.db]); }
      if (this.mode === 'versionchange') this.db._aborted(); this.db._done(this);
      if (was !== 'waiting' || true) addTimer(() => fire(this, new Event('abort', { bubbles: true }), [this.db]), 0, false, []);
    }
    abort() { if (this._state === 'finished') throw new DOMException('The transaction has finished.', 'InvalidStateError'); this._abort(null); }
    commit() { if (this._state === 'running' && !this._queue.length) this._finish(); }
  }
  addHandlers(IDBTransaction.prototype, ['complete', 'error', 'abort']);
  const writable = (tx) => { if (tx.mode === 'readonly') throw new DOMException('The transaction is read-only.', 'ReadOnlyError'); };
  // Where a store and its indexes keep their entries.
  const spaceOf = (store, index) => index === undefined ? 's' + store : 'i' + store + '\0' + index;
  const indexEntries = (definition, value) => {
    const found = atPath(value, definition.keyPath), out = new Set();
    if (definition.multiEntry && Array.isArray(found)) { for (const one of found) { const t = keyText(one); if (t !== null) out.add(t); } } else if (found !== undefined) { const t = keyText(found); if (t !== null) out.add(t); }
    return [...out];
  };
  const scanned = (id, space, range, reverse, most) => { const list = native.idbScan(id, space, range[0], range[1], range[2], range[3], reverse, most) || []; const out = []; for (let i = 0; i < list.length; i += 2) out.push([list[i], list[i + 1]]); return out; };
  class IDBObjectStore {
    constructor(transaction, name) { this.transaction = transaction; define(this, '_name', name); }
    _def() { const d = this.transaction._schema().stores[this._name]; if (!d) throw new DOMException('The store was deleted.', 'InvalidStateError'); return d; }
    get name() { return this._name; } get keyPath() { return this._def().keyPath; } get autoIncrement() { return this._def().autoIncrement; } get indexNames() { return names(this._def().indexes); }
    _put(value, key, adding) {
      const tx = this.transaction; writable(tx); const shape = this._def();
      if (shape.keyPath !== null && key !== undefined) throw dataError('A key was given to a store with a key path.');
      const copy = unpack(pack(value)); let primary = shape.keyPath !== null ? atPath(copy, shape.keyPath) : key;
      return tx._request(this, () => {
        // As the transaction sees it, which may have changed since.
        const def = this._def();
        if (primary === undefined) {
          if (!def.autoIncrement) throw dataError('There is no key.');
          primary = ++def.current;
          if (def.keyPath !== null) { const parts = def.keyPath.split('.'); let at = copy; for (const part of parts.slice(0, -1)) at = at[part] ??= {}; at[parts.at(-1)] = primary; }
        } else if (def.autoIncrement && typeof primary === 'number' && primary >= def.current) def.current = Math.floor(primary);
        const text = validKey(primary), space = spaceOf(this._name), before = native.idbGet(tx._id, space, text);
        if (adding && before !== null && before !== undefined) throw new DOMException('A record with that key exists.', 'ConstraintError');
        const old = before === null || before === undefined ? null : unpack(before);
        for (const [name, index] of Object.entries(def.indexes)) {
          const space = spaceOf(this._name, name), fresh = indexEntries(index, copy);
          if (index.unique) for (const entry of fresh) { const there = scanned(tx._id, space, [entry, entry + '￿', false, false], false, 2).filter(([, p]) => p !== text); if (there.length) throw new DOMException(`The index '${name}' already has that key.`, 'ConstraintError'); }
          if (old !== null) for (const entry of indexEntries(index, old)) native.idbPut(tx._id, space, entry + text, null);
          for (const entry of fresh) native.idbPut(tx._id, space, entry + text, text);
        }
        native.idbPut(tx._id, space, text, pack(copy)); return primary;
      });
    }
    put(value, key) { return this._put(value, key, false); } add(value, key) { return this._put(value, key, true); }
    _remove(tx, text) {
      const def = this._def(), space = spaceOf(this._name), before = native.idbGet(tx._id, space, text); if (before === null || before === undefined) return;
      const old = unpack(before); for (const [name, index] of Object.entries(def.indexes)) for (const entry of indexEntries(index, old)) native.idbPut(tx._id, spaceOf(this._name, name), entry + text, null);
      native.idbPut(tx._id, space, text, null);
    }
    delete(query) { const tx = this.transaction; writable(tx); const range = rangeOf(query); return tx._request(this, () => { for (const [text] of scanned(tx._id, spaceOf(this._name), range, false, 1e9)) this._remove(tx, text); }); }
    clear() { const tx = this.transaction; writable(tx); return tx._request(this, () => { native.idbEmpty(tx._id, spaceOf(this._name)); for (const name of Object.keys(this._def().indexes)) native.idbEmpty(tx._id, spaceOf(this._name, name)); }); }
    _read(query, work) { const tx = this.transaction; this._def(); const range = rangeOf(query); return tx._request(this, () => work(tx._id, range)); }
    get(query) { if (query === undefined) throw dataError('No key was given.'); return this._read(query, (id, range) => { const [hit] = scanned(id, spaceOf(this._name), range, false, 1); return hit ? unpack(hit[1]) : undefined; }); }
    getKey(query) { return this._read(query, (id, range) => { const [hit] = scanned(id, spaceOf(this._name), range, false, 1); return hit ? keyOf(hit[0]) : undefined; }); }
    getAll(query, count) { if (query && typeof query === 'object' && !(query instanceof IDBKeyRange) && !Array.isArray(query) && !(query instanceof Date) && !ArrayBuffer.isView(query) && !(query instanceof ArrayBuffer)) { count = query.count; query = query.query; } return this._read(query, (id, range) => scanned(id, spaceOf(this._name), range, false, count > 0 ? count : 1e9).map(([, v]) => unpack(v))); }
    getAllKeys(query, count) { return this._read(query, (id, range) => scanned(id, spaceOf(this._name), range, false, count > 0 ? count : 1e9).map(([k]) => keyOf(k))); }
    count(query) { return this._read(query, (id, range) => scanned(id, spaceOf(this._name), range, false, 1e9).length); }
    openCursor(query, direction) { return openCursor(this, query, direction, true); }
    openKeyCursor(query, direction) { return openCursor(this, query, direction, false); }
    index(name) { if (!this._def().indexes[name]) throw new DOMException(`No index named ${name}.`, 'NotFoundError'); return new IDBIndex(this, name); }
    createIndex(name, keyPath, options = {}) {
      const tx = this.transaction; if (tx.mode !== 'versionchange') throw new DOMException('Indexes are made while upgrading.', 'InvalidStateError');
      const def = this._def(); if (def.indexes[name]) throw new DOMException(`An index named ${name} exists.`, 'ConstraintError');
      const index = { keyPath, unique: !!options.unique, multiEntry: !!options.multiEntry }; def.indexes[name] = index;
      for (const [text, value] of scanned(tx._id, spaceOf(this._name), [null, null, false, false], false, 1e9)) for (const entry of indexEntries(index, unpack(value))) native.idbPut(tx._id, spaceOf(this._name, name), entry + text, text);
      return new IDBIndex(this, name);
    }
    deleteIndex(name) { const tx = this.transaction; if (tx.mode !== 'versionchange') throw new DOMException('Indexes are removed while upgrading.', 'InvalidStateError'); const def = this._def(); if (!def.indexes[name]) throw new DOMException(`No index named ${name}.`, 'NotFoundError'); delete def.indexes[name]; native.idbEmpty(tx._id, spaceOf(this._name, name)); }
  }
  class IDBIndex {
    constructor(store, name) { this.objectStore = store; define(this, '_name', name); }
    _def() { const d = this.objectStore._def().indexes[this._name]; if (!d) throw new DOMException('The index was deleted.', 'InvalidStateError'); return d; }
    get name() { return this._name; } get keyPath() { return this._def().keyPath; } get unique() { return this._def().unique; } get multiEntry() { return this._def().multiEntry; }
    // Entries in a range of index keys, each with the key of its record.
    _entries(id, range, reverse, most, from = null, open = true) {
      const [l, u, lo, uo] = range; let low = [l, false], high = [u === null ? null : u + '\uffff', false];
      if (from !== null) { if (reverse) high = [from, open]; else low = [from, open]; }
      const inside = ([k, p]) => { const own = k.slice(0, k.length - p.length); return (l === null || own > l || !lo && own === l) && (u === null || own < u || !uo && own === u); };
      const out = []; let bound = null;
      // Entries outside the range of index keys are passed over a few at a time.
      for (; ;) {
        const range = bound === null ? [low[0], high[0], low[1], high[1]] : reverse ? [low[0], bound, low[1], true] : [bound, high[0], true, high[1]];
        const found = scanned(id, spaceOf(this.objectStore._name, this._name), range, reverse, Math.min(most - out.length + 16, 1e9));
        for (const entry of found) { if (inside(entry)) { out.push(entry); if (out.length >= most) return out; } }
        if (found.length < Math.min(most - out.length + 16, 1e9) || !found.length) return out;
        bound = found.at(-1)[0];
      }
    }
    _read(query, work) { const store = this.objectStore, tx = store.transaction; this._def(); const range = rangeOf(query); return tx._request(this, () => work(tx._id, range)); }
    _value(id, primary) { return unpack(native.idbGet(id, spaceOf(this.objectStore._name), primary)); }
    get(query) { return this._read(query, (id, range) => { const [hit] = this._entries(id, range, false, 1); return hit ? this._value(id, hit[1]) : undefined; }); }
    getKey(query) { return this._read(query, (id, range) => { const [hit] = this._entries(id, range, false, 1); return hit ? keyOf(hit[1]) : undefined; }); }
    getAll(query, count) { return this._read(query, (id, range) => this._entries(id, range, false, count > 0 ? count : 1e9).map(([, p]) => this._value(id, p))); }
    getAllKeys(query, count) { return this._read(query, (id, range) => this._entries(id, range, false, count > 0 ? count : 1e9).map(([, p]) => keyOf(p))); }
    count(query) { return this._read(query, (id, range) => this._entries(id, range, false, 1e9).length); }
    openCursor(query, direction) { return openCursor(this, query, direction, true); }
    openKeyCursor(query, direction) { return openCursor(this, query, direction, false); }
  }
  class IDBCursor {
    constructor(source, request, direction, withValue) { this.source = source; this.request = request; this.direction = direction; for (const [k, v] of Object.entries({ _with: withValue, _key: undefined, _primary: undefined, _value: undefined, _at: null, _range: null, _got: false })) define(this, k, v); }
    get key() { return this._key; } get primaryKey() { return this._primary; }
    _store() { return this.source instanceof IDBIndex ? this.source.objectStore : this.source; }
    _move(skip, target) {
      const tx = this._store().transaction; if (!this._got) throw new DOMException('The cursor is moving.', 'InvalidStateError'); this._got = false;
      tx._request(this.source, () => this._seek(tx._id, skip, target), this.request); this.request.readyState = 'pending';
    }
    // Moves on by `skip` entries, or to a key, and says what is there.
    _seek(id, skip = 1, target = null) {
      const reverse = this.direction.startsWith('prev'), unique = this.direction.endsWith('unique'), index = this.source instanceof IDBIndex;
      for (let left = skip; left > 0; left--) {
        const [l, u, lo, uo] = this._range, at = this._at, own = at === null ? null : at.slice(0, at.length - this._primaryText.length);
        let hit;
        if (index) {
          let from = at, open = true;
          if (at !== null && unique) from = reverse ? own : own + '\uffff';
          if (target !== null && left === 1) [from, open] = [reverse ? target + '\uffff' : target, false];
          hit = this.source._entries(id, this._range, reverse, 1, from, open)[0];
        } else {
          let range = [l, u, lo, uo];
          if (at !== null) range = reverse ? [l, at, lo, true] : [at, u, true, uo];
          if (target !== null && left === 1) range = reverse ? [l, target, lo, false] : [target, u, false, uo];
          hit = scanned(id, spaceOf(this._store()._name), range, reverse, 1)[0];
        }
        if (!hit) { this._at = null; return null; }
        const [text, other] = hit; this._at = text;
        if (index) { this._primaryText = other; this._key = keyOf(text.slice(0, text.length - other.length)); this._primary = keyOf(other); if (this._with) this._value = this.source._value(id, other); }
        else { this._primaryText = text; this._key = this._primary = keyOf(text); if (this._with) this._value = unpack(other); }
      }
      this._got = true; return this;
    }
    advance(count) { if (!(count > 0)) throw new TypeError('The count is not positive.'); this._move(count); }
    continue(key) { this._move(1, key === undefined ? null : validKey(key)); }
    continuePrimaryKey(key, primary) { this._move(1, validKey(key) + validKey(primary)); }
    update(value) { const store = this._store(); if (store.keyPath !== null) { const key = atPath(value, store.keyPath); if (keyText(key) !== this._primaryText) throw dataError('The key of the value changed.'); return store.put(value); } return store.put(value, this._primary); }
    delete() { const store = this._store(), tx = store.transaction; writable(tx); const text = this._primaryText; return tx._request(store, () => { store._remove(tx, text); }); }
  }
  class IDBCursorWithValue extends IDBCursor { get value() { return this._value; } }
  const openCursor = (source, query, direction = 'next', withValue) => {
    const store = source instanceof IDBIndex ? source.objectStore : source, tx = store.transaction, request = new IDBRequest(source, tx);
    const cursor = new (withValue ? IDBCursorWithValue : IDBCursor)(source, request, direction, withValue); cursor._range = rangeOf(query);
    if (source instanceof IDBIndex && cursor._range[1] !== null) { /* index ranges are cut in _entries */ }
    cursor._got = true; cursor._got = false;
    return tx._request(source, () => cursor._seek(tx._id, 1), request);
  };
  let connectionId = 0; const connections = new Set();
  class IDBDatabase extends EventTarget {
    constructor(name, meta) { super(); this.name = name; for (const [k, v] of Object.entries({ _meta: meta, _closed: false, _running: [], _waiting: [], _upgrade: null, _id: ++connectionId })) define(this, k, v); }
    get version() { return this._meta.version; } get objectStoreNames() { return names(this._meta.stores); }
    createObjectStore(name, options = {}) {
      const tx = this._upgrade; if (!tx || tx._state !== 'running') throw new DOMException('Stores are made while upgrading.', 'InvalidStateError');
      if (tx._meta.stores[name]) throw new DOMException(`A store named ${name} exists.`, 'ConstraintError');
      const keyPath = options.keyPath ?? null; if (options.autoIncrement && (keyPath === '' || Array.isArray(keyPath))) throw new DOMException('That key path cannot have keys made for it.', 'InvalidAccessError');
      tx._meta.stores[name] = { keyPath, autoIncrement: !!options.autoIncrement, current: 0, indexes: {} }; tx._stores.push(name); this._meta = tx._meta;
      return tx.objectStore(name);
    }
    deleteObjectStore(name) {
      const tx = this._upgrade; if (!tx || tx._state !== 'running') throw new DOMException('Stores are removed while upgrading.', 'InvalidStateError');
      const def = tx._meta.stores[name]; if (!def) throw new DOMException(`No store named ${name}.`, 'NotFoundError');
      for (const index of Object.keys(def.indexes)) native.idbEmpty(tx._id, spaceOf(name, index)); native.idbEmpty(tx._id, spaceOf(name)); delete tx._meta.stores[name];
    }
    transaction(stores, mode = 'readonly', options = {}) {
      if (this._closed) throw new DOMException('The connection is closing.', 'InvalidStateError');
      if (this._upgrade && this._upgrade._state !== 'finished') throw new DOMException('An upgrade is running.', 'InvalidStateError');
      stores = [...new Set(typeof stores === 'string' ? [stores] : [...stores])]; if (!stores.length) throw new DOMException('No stores were named.', 'InvalidAccessError');
      for (const name of stores) if (!this._meta.stores[name]) throw new DOMException(`No objectStore named ${name}.`, 'NotFoundError');
      if (!/^(readonly|readwrite)$/.test(mode)) throw new TypeError('The mode is not valid.');
      const tx = new IDBTransaction(this, stores, mode); tx.durability = options.durability || 'default'; tx._active = true;
      this._waiting.push(tx); addTimer(() => { tx._active = false; this._schedule(); }, 0, false, []); return tx;
    }
    // Starts the transactions that nothing running stands in the way of, in order.
    _schedule() {
      for (const tx of [...this._waiting]) {
        if (tx._state !== 'waiting') { this._waiting.splice(this._waiting.indexOf(tx), 1); continue; }
        const clash = (other) => other._stores.some((name) => tx._stores.includes(name)) && (other.mode !== 'readonly' || tx.mode !== 'readonly');
        const earlier = this._waiting.slice(0, this._waiting.indexOf(tx));
        if (this._running.some(clash) || earlier.some(clash)) continue;
        this._waiting.splice(this._waiting.indexOf(tx), 1); this._running.push(tx); tx._start();
      }
    }
    _done(tx) { this._running = this._running.filter((other) => other !== tx); this._schedule(); }
    _aborted() { }
    close() { if (this._closed) return; this._closed = true; connections.delete(this); native.idbConnect(this.name, -1); }
  }
  addHandlers(IDBDatabase.prototype, ['abort', 'close', 'error', 'versionchange']);
  const emptyMeta = () => ({ version: 0, stores: {} });
  const openDatabase = (request, name, version) => {
    const others = () => [...connections].filter((db) => db.name === name && !db._closed);
    const known = native.idbMeta(name), meta = known ? JSON.parse(known) : emptyMeta(), old = meta.version;
    if (version === undefined) version = Math.max(old, 1);
    if (version < old) { request.readyState = 'done'; request._error = new DOMException(`The requested version (${version}) is less than the existing version (${old}).`, 'VersionError'); fire(request, new Event('error', { bubbles: true, cancelable: true })); return; }
    const opened = () => { const db = new IDBDatabase(name, meta); connections.add(db); native.idbConnect(name, 1); return db; };
    if (version === old) { const db = opened(); request.readyState = 'done'; request._result = db; fire(request, new Event('success')); return; }
    // Others with it open are asked to close it first.
    for (const db of others()) db.dispatchEvent(new IDBVersionChangeEvent('versionchange', { oldVersion: old, newVersion: version }));
    const upgrade = () => {
      if (others().length || native.idbOthers(name) > 0) { if (!request._blocked) { request._blocked = true; native.idbAskClose(name); fire(request, new IDBVersionChangeEvent('blocked', { oldVersion: old, newVersion: version })); } addTimer(upgrade, 50, false, []); return; }
      const db = opened(), tx = new IDBTransaction(db, Object.keys(meta.stores), 'versionchange');
      db._upgrade = tx; request.transaction = tx; db._running.push(tx); tx._start(); tx._meta = JSON.parse(JSON.stringify(meta)); tx._meta.version = version; db._meta = tx._meta;
      request.readyState = 'done'; request._result = db; tx._active = true;
      try { fire(request, new IDBVersionChangeEvent('upgradeneeded', { oldVersion: old, newVersion: version })); } catch (e) { report(e); tx._abort(new DOMException('The upgrade failed.', 'AbortError')); }
      tx._active = false;
      tx.addEventListener('complete', () => { request.transaction = null; db._upgrade = null; if (!db._closed) fire(request, new Event('success')); else { request._result = undefined; request._error = new DOMException('The connection was closed.', 'AbortError'); fire(request, new Event('error', { bubbles: true, cancelable: true })); } });
      tx.addEventListener('abort', () => { request.transaction = null; db._meta = meta; db.close(); request._result = undefined; request._error = tx.error || new DOMException('The upgrade was aborted.', 'AbortError'); fire(request, new Event('error', { bubbles: true, cancelable: true })); });
      tx._wake();
    };
    upgrade();
  };
  const indexedDB = {
    open(name, version) {
      name = String(name); if (version !== undefined) { version = Number(version); if (!Number.isInteger(version) || version < 1) throw new TypeError('The version is not valid.'); }
      const request = new IDBOpenDBRequest(null, null); addTimer(() => openDatabase(request, name, version), 0, false, []); return request;
    },
    deleteDatabase(name) {
      name = String(name); const request = new IDBOpenDBRequest(null, null);
      addTimer(() => { const known = native.idbMeta(name), old = known ? JSON.parse(known).version : 0; for (const db of [...connections].filter((db) => db.name === name)) { db.dispatchEvent(new IDBVersionChangeEvent('versionchange', { oldVersion: old, newVersion: null })); db.close(); } native.idbDelete(name); request.readyState = 'done'; request._result = undefined; fire(request, new IDBVersionChangeEvent('success', { oldVersion: old, newVersion: null })); }, 0, false, []);
      return request;
    },
    databases() { const list = native.idbDatabases() || []; const out = []; for (let i = 0; i < list.length; i += 2) out.push({ name: list[i], version: JSON.parse(list[i + 1]).version }); return Promise.resolve(out); },
    cmp(a, b) { const x = validKey(a), y = validKey(b); return x < y ? -1 : x > y ? 1 : 0; },
  };
  class IDBFactory { } Object.setPrototypeOf(indexedDB, IDBFactory.prototype);
  // The window of another page, as far as it can be seen from here.
  const otherWindow = (kind, node) => {
    const denied = (what) => { throw new DOMException(`Blocked a frame with origin "${location.origin}" from accessing ${what} of another frame.`, 'SecurityError'); };
    const goTo = (address) => { const url = new URL(address, document.baseURI).href; if (kind === 'frame') node.src = url; else native.leave(url); };
    const place = new Proxy({}, { get(_, name) { if (name === 'replace' || name === 'assign') return goTo; if (typeof name === 'symbol') return undefined; return denied('location'); }, set(_, name, value) { if (name === 'href') { goTo(value); return true; } return denied('location'); } });
    const post = (data, origin = '/', transfer) => { if (origin && typeof origin === 'object') { transfer = origin.transfer; origin = origin.targetOrigin || '/'; } origin = String(origin); if (origin !== '*' && origin !== '/') { try { origin = new URL(origin).origin; } catch (_) { throw new DOMException(`Invalid target origin '${origin}'.`, 'SyntaxError'); } } const ports = transferOf(transfer), route = [kind, node ? node[ID] : -1]; native.postMessage(route[0], route[1], ports.length ? PORT_MARK + JSON.stringify({ c: null, p: sendPorts(ports, route), d: pack(data) }) : pack(data), origin); };
    let self; const around = () => kind === 'frame' ? global : kind === 'parent' ? topWindow : self;
    const seen = { postMessage: post, close() { }, focus() { if (kind === 'frame') node.focus(); }, blur() { }, closed: false, length: 0, opener: null };
    // A page of the same origin is open to this one, as it is in other browsers.
    const real = () => native.windowOf(kind === 'frame' ? node[ID] : kind === 'parent' ? -2 : -3);
    return self = new Proxy(Object.create(null), {
      get(_, name) {
        if (name in seen) return kind === 'frame' && name === 'closed' ? !node.isConnected : seen[name];
        if (name === 'window' || name === 'self' || name === 'frames') return self; if (name === 'parent') return around(); if (name === 'top') return kind === 'frame' && !framed ? global : topWindow;
        const open = real(); if (open) return open[name];
        if (name === 'location') return place;
        if (typeof name === 'symbol' || name === 'then' || name === 'toJSON') return undefined;
        return denied(`the property "${name}"`);
      },
      set(_, name, value) { const open = real(); if (open) { open[name] = value; return true; } if (name === 'location') { goTo(value); return true; } return denied(`the property "${String(name)}"`); },
      has(_, name) { const open = real(); return open ? name in open : name in seen || name === 'location' || name === 'parent' || name === 'top'; }, getPrototypeOf() { return null; }, ownKeys() { return []; }, defineProperty() { return denied('a property'); }, deleteProperty() { return denied('a property'); },
    });
  };
  // A window this page opened, or with no number the one that opened this page's.
  const remoteWindow = (id) => {
    const denied = (what) => { throw new DOMException(`Blocked a page with origin "${location.origin}" from accessing ${what} of another window.`, 'SecurityError'); };
    const goTo = (address) => { if (id >= 0) native.windowGo(id, new URL(address, document.baseURI).href); };
    const place = new Proxy({}, { get(_, name) { if (name === 'replace' || name === 'assign') return goTo; if (typeof name === 'symbol') return undefined; return denied('location'); }, set(_, name, value) { if (name === 'href') { goTo(value); return true; } return denied('location'); } });
    const post = (data, origin = '/') => { if (origin && typeof origin === 'object') origin = origin.targetOrigin || '/'; origin = String(origin); if (origin !== '*' && origin !== '/') { try { origin = new URL(origin).origin; } catch (_) { throw new DOMException(`Invalid target origin '${origin}'.`, 'SyntaxError'); } } native.windowSay(id, pack(data), origin); };
    let self; const seen = { postMessage: post, close() { if (id >= 0) native.windowClose(id); }, focus() { if (id >= 0) native.windowFocus(id); }, blur() { }, closed: false, length: 0, opener: id >= 0 ? global : null };
    const real = () => seen.closed ? null : native.windowOf(id >= 0 ? -1000 - id : -1);
    self = new Proxy(Object.create(null), {
      get(_, name) { if (name in seen) return seen[name]; if (name === 'window' || name === 'self' || name === 'frames' || name === 'parent' || name === 'top') return self; const open = real(); if (open) return open[name]; if (name === 'location') return place; if (typeof name === 'symbol' || name === 'then' || name === 'toJSON') return undefined; return denied(`the property "${name}"`); },
      set(_, name, value) { const open = real(); if (open) { open[name] = value; return true; } if (name === 'location') { goTo(value); return true; } if (name === 'opener') return true; return denied(`the property "${String(name)}"`); },
      has(_, name) { const open = real(); return open ? name in open : name in seen || name === 'location'; }, getPrototypeOf() { return null; }, ownKeys() { return []; }, defineProperty() { return denied('a property'); }, deleteProperty() { return denied('a property'); },
    });
    return { self, seen, goTo };
  };
  let windowId = 0, opener = null; const openWindows = new Map();
  const openWindow = (address = '', name = '_blank', features = '') => {
    let url = 'about:blank'; name = String(name); if (String(address) !== '') { try { url = new URL(address, document.baseURI).href; } catch (_) { throw new DOMException(`The URL '${address}' is invalid.`, 'SyntaxError'); } }
    if (/^_(self|top|parent)$/i.test(name)) { if (framed && !/^_self$/i.test(name)) native.leave(url); else go(url); return global; }
    const alone = /\bno(opener|referrer)\b/i.test(features), known = name && !/^_blank$/i.test(name) ? [...openWindows.values()].find((w) => w.name === name && !w.seen.closed) : null;
    if (known && !alone) { if (String(address) !== '') known.goTo(url); known.seen.focus(); return known.self; }
    const id = ++windowId; if (!native.openWindow(id, url, !alone)) return null;
    if (alone || framed) return null;
    const opened = { ...remoteWindow(id), name }; openWindows.set(id, opened); return opened.self;
  };
  const followLink = (link) => { const target = (link.getAttribute('target') || '').toLowerCase(); if (target && !/^_(self|top|parent)$/.test(target)) openWindow(link.href, '_blank', 'noopener'); else if (framed && /^_(top|parent)$/.test(target)) native.leave(link.href); else go(link.href); };
  // ---- Clipboard ----
  class DataTransferItemList { constructor(list) { list.forEach((item, i) => { this[i] = item; }); define(this, 'length', list.length); } [Symbol.iterator]() { return Array.prototype.slice.call(this)[Symbol.iterator](); } }
  class DataTransfer {
    constructor() { define(this, '_m', new Map()); this.dropEffect = 'none'; this.effectAllowed = 'uninitialized'; }
    _type(t) { t = String(t).toLowerCase(); return t === 'text' ? 'text/plain' : t === 'url' ? 'text/uri-list' : t; }
    getData(t) { return this._m.get(this._type(t)) || ''; } setData(t, v) { this._m.set(this._type(t), String(v)); } clearData(t) { if (t === undefined) this._m.clear(); else this._m.delete(this._type(t)); }
    get types() { return [...this._m.keys()]; } get files() { return []; } get items() { return new DataTransferItemList([...this._m].map(([type, value]) => ({ kind: 'string', type, getAsString(f) { setTimeout(() => f(value)); }, getAsFile: () => null }))); } setDragImage() { }
  }
  class ClipboardItem { constructor(data) { define(this, '_d', data); } get types() { return Object.keys(this._d); } async getType(type) { if (!(type in this._d)) throw new DOMException('There is no such type.', 'NotFoundError'); const v = await this._d[type]; return v instanceof Blob ? v : new Blob([v], { type }); } static supports(type) { return /^text\/(plain|html)$/.test(type); } }
  const refused = () => new DOMException('The clipboard may only be used right after a click or a key.', 'NotAllowedError');
  let pasteId = 0; const pastes = new Map();
  class Clipboard extends EventTarget {
    async writeText(text) { if (!native.copy(String(text))) throw refused(); }
    readText() { return new Promise((resolve, reject) => { const id = ++pasteId; pastes.set(id, { resolve, reject }); if (!native.paste(id)) { pastes.delete(id); reject(refused()); } }); }
    async write(items) { if (!native.isActive()) throw refused(); const item = [...items][0], type = item && ['text/plain', 'text/html'].find((t) => item.types.includes(t)); if (!type) throw new DOMException('Only text can be copied.', 'NotAllowedError'); let text = await (await item.getType(type)).text(); if (type === 'text/html') text = new DOMParser().parseFromString(text, 'text/html').body.textContent; if (!native.copy(text)) throw refused(); }
    async read() { return [new ClipboardItem({ 'text/plain': new Blob([await this.readText()], { type: 'text/plain' }) })]; }
  }
  // Lets the page say what is copied. Returns nothing where it leaves that alone.
  const copying = (cut) => { const data = new DataTransfer(), target = document.deepActive() || document.body || document, event = new ClipboardEvent(cut ? 'cut' : 'copy', { bubbles: true, cancelable: true, composed: true, clipboardData: data }); return target.dispatchEvent(event) ? null : data.getData('text/plain'); };
  const runCommand = (name, _, value) => {
    name = String(name).toLowerCase(); const field = document.deepActive(), typing = field && /^(input|textarea)$/.test(field.localName) && !field.readOnly && !field.disabled;
    const put = (text, inputType) => { field.setRangeText(text, field.selectionStart, field.selectionEnd, 'end'); field.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType, data: text })); };
    if (name === 'copy' || name === 'cut') { const own = copying(name === 'cut'), text = own === null ? native.selectedText() || '' : own; if (!text) return false; const done = native.copy(text); if (done && own === null && name === 'cut' && typing) put('', 'deleteByCut'); return done; }
    if (name === 'inserttext' && typing) { put(String(value ?? ''), 'insertText'); return true; }
    if (name === 'selectall') { if (typing) field.select(); else selectionObject.selectAllChildren(document.body); return true; }
    return false;
  };
  const framed = native.isFramed(), origins = native.frameOrigin();
  const parentWindow = framed ? otherWindow('parent') : null, topWindow = framed ? (origins.length > 1 ? otherWindow('top') : parentWindow) : null;
  const frameWindows = new WeakMap();
  const frameWindow = (node) => { if (!node.isConnected) return null; let w = frameWindows.get(node); if (!w) frameWindows.set(node, w = otherWindow('frame', node)); return w; };
  const frameList = () => [...document.querySelectorAll('iframe')];
  // ---- Window ----
  const format = (v, depth = 0) => {
    if (typeof v === 'string') return depth ? JSON.stringify(v) : v;
    if (v instanceof Error) return v.stack || String(v); if (v instanceof Element) return `<${v.localName}>`;
    if (typeof v !== 'object' || v === null) return typeof v === 'function' ? `[function ${v.name}]` : String(v);
    if (depth > 2) return Array.isArray(v) ? '[…]' : '{…}';
    try { if (Array.isArray(v)) return '[' + v.slice(0, 50).map((x) => format(x, depth + 1)).join(', ') + ']'; return '{' + Object.keys(v).slice(0, 30).map((k) => `${k}: ${format(v[k], depth + 1)}`).join(', ') + '}'; } catch (_) { return '[object]'; }
  };
  const logger = (level) => (...args) => { let text = args; if (typeof args[0] === 'string' && /%[sdifoOc]/.test(args[0])) { let i = 1; const head = args[0].replace(/%([sdifoOc%])/g, (m, c) => c === '%' ? '%' : i < args.length ? (c === 'c' ? (i++, '') : format(args[i++])) : m); text = [head, ...args.slice(i)]; } native.log((level ? level + ': ' : '') + text.map((a) => format(a)).join(' ')); };
  const quiet = () => { };
  const console = { log: logger(''), info: logger('info'), warn: logger('warning'), error: logger('error'), debug: logger('debug'), trace: logger('trace'), dir: logger(''), table: logger(''), assert: (ok, ...a) => { if (!ok) logger('error')('assertion failed', ...a); }, group: quiet, groupCollapsed: quiet, groupEnd: quiet, time: quiet, timeEnd: quiet, timeLog: quiet, count: quiet, countReset: quiet, clear: quiet, profile: quiet, profileEnd: quiet, timeStamp: quiet };
  const computedStyles = (element) => {
    const target = new CSSStyleDeclaration();
    define(target, '_read', () => new Map()); define(target, '_write', quiet);
    define(target, 'getPropertyValue', (name) => native.style(element[ID], name) ?? (name.startsWith('--') ? customProperty(element, name) : ''));
    return styleProxy(target);
  };
  const customProperty = (element, name) => { for (let e = element; e; e = e.parentElement) { const v = e.style && e.style.getPropertyValue(name); if (v) return v; } return ''; };
  const queries = new Set();
  class MediaQueryList extends EventTarget { constructor(media) { super(); this.media = media; define(this, '_last', this.matches); } get matches() { return !!native.media(this.media); } addListener(f) { this.addEventListener('change', f); } removeListener(f) { this.removeEventListener('change', f); } }
  addHandlers(MediaQueryList.prototype, ['change']);
  const matchMedia = (text) => { const q = new MediaQueryList(String(text)); queries.add(new WeakRef(q)); if (queries.size > 2000) queries.delete(queries.values().next().value); return q; };
  class Navigator { }
  // The built-in PDF viewer, listed as every browser now lists it: five names for one viewer.
  const PDF_PLUGINS = (() => {
    class MimeType { } class Plugin { } class MimeTypeArray { } class PluginArray { refresh() { } }
    const list = (array, items, name) => {
      items.forEach((item, i) => { Object.defineProperty(array, i, { value: item, enumerable: true }); Object.defineProperty(array, item[name], { value: item, configurable: true }); });
      Object.defineProperties(array, { length: { value: items.length }, item: { value: (i) => items[i >>> 0] ?? null }, namedItem: { value: (key) => items.find((item) => item[name] === String(key)) ?? null }, [Symbol.iterator]: { value: () => items[Symbol.iterator]() } });
      return array;
    };
    const fixed = (object, values) => { for (const [key, value] of Object.entries(values)) Object.defineProperty(object, key, { value, enumerable: true }); return object; };
    const types = ['application/pdf', 'text/pdf'].map((type) => fixed(new MimeType(), { type, suffixes: 'pdf', description: 'Portable Document Format' }));
    const plugins = ['PDF Viewer', 'Chrome PDF Viewer', 'Chromium PDF Viewer', 'Microsoft Edge PDF Viewer', 'WebKit built-in PDF'].map((name) => list(fixed(new Plugin(), { name, filename: 'internal-pdf-viewer', description: 'Portable Document Format' }), types, 'type'));
    for (const type of types) Object.defineProperty(type, 'enabledPlugin', { value: plugins[0], enumerable: true });
    Object.assign(globalThis, { MimeType, Plugin, MimeTypeArray, PluginArray });
    return { plugins: list(new PluginArray(), plugins, 'name'), mimeTypes: list(new MimeTypeArray(), types, 'type') };
  })();
  const navigator = new Navigator();
  Object.defineProperties(Navigator.prototype, Object.fromEntries(Object.entries({
    userAgent: native.userAgent(), appName: 'Netscape', appVersion: native.userAgent().replace('Mozilla/', ''), product: 'Gecko', vendor: 'Google Inc.', platform: /Macintosh/.test(native.userAgent()) ? 'MacIntel' : /Windows/.test(native.userAgent()) ? 'Win32' : 'Linux x86_64', language: 'en-US', languages: ['en-US', 'en'], onLine: true, cookieEnabled: true, doNotTrack: null, hardwareConcurrency: 4, maxTouchPoints: 0, webdriver: false, pdfViewerEnabled: true, plugins: PDF_PLUGINS.plugins, mimeTypes: PDF_PLUGINS.mimeTypes, standalone: false, userActivation: { get hasBeenActive() { return native.isActive(); }, get isActive() { return native.isActive(); } },
    userAgentData: (() => {
      // Client hints, the same as the headers sent with each request.
      const brands = native.brands().split(', ').map((entry) => { const [, brand, version] = entry.match(/"([^"]*)";v="([^"]*)"/) || []; return { brand, version }; });
      const platform = native.platform(), full = native.userAgent().match(/Chrome\/([\d.]+)/)?.[1] || '';
      const data = { brands, mobile: false, platform,
        getHighEntropyValues: (hints) => Promise.resolve(Object.fromEntries([['brands', brands], ['mobile', false], ['platform', platform],
          ...[['architecture', /arm/i.test(native.arch()) ? 'arm' : 'x86'], ['bitness', '64'], ['model', ''], ['platformVersion', native.osVersion()],
            ['uaFullVersion', full], ['fullVersionList', brands.map((b) => ({ brand: b.brand, version: b.brand === 'Chromium' ? full : b.version }))], ['wow64', false]]
            .filter(([name]) => (hints || []).includes(name))])),
        toJSON() { return { brands, mobile: false, platform }; } };
      return data;
    })(),
    sendBeacon: () => false, vibrate: () => false, javaEnabled: () => false,
    clipboard: new Clipboard(),
    geolocation: { getCurrentPosition(_, fail) { if (fail) setTimeout(() => fail({ code: 1, message: 'denied' })); }, watchPosition: () => 0, clearWatch: quiet },
    permissions: { query: (what) => Promise.resolve({ name: what && what.name, state: { 'clipboard-write': 'granted', 'clipboard-read': 'prompt' }[what && what.name] || 'denied', onchange: null, addEventListener: quiet, removeEventListener: quiet }) },
    locks: { request: (name, options, callback) => Promise.resolve().then(() => (callback || options)({ name, mode: 'exclusive' })), query: () => Promise.resolve({ held: [], pending: [] }) },
    storage: { estimate: () => Promise.resolve({ quota: 0, usage: 0 }), persist: () => Promise.resolve(false) }, mediaDevices: { getUserMedia: () => Promise.reject(new DOMException('Not allowed.', 'NotAllowedError')), enumerateDevices: () => Promise.resolve([]) },
  }).map(([k, value]) => [k, { get: () => value, configurable: true, enumerable: true }])));
  const performance = { now: () => native.now(), timeOrigin: Date.now() - native.now(), timing: { navigationStart: Date.now() - native.now() }, mark: () => ({}), measure: () => ({}), clearMarks: quiet, clearMeasures: quiet, getEntries: () => [], getEntriesByType: () => [], getEntriesByName: () => [], setResourceTimingBufferSize: quiet, addEventListener: quiet, removeEventListener: quiet, toJSON: () => ({}) };
  const CSS = { escape: (s) => String(s).replace(/[\0-\x1f\x7f]|^-?\d|^-$|[^\w\-\x80-￿]/g, (c) => /[\0-\x1f\x7f]|^-?\d/.test(c) ? c.replace(/[\0-\x1f\x7f\d]/, (d) => '\\' + d.charCodeAt(0).toString(16) + ' ') : '\\' + c), supports: () => true };
  const whenDefined = new Map();
  const customElements = {
    define(name, constructor, options) {
      name = String(name);
      if (typeof constructor !== 'function') throw new TypeError('not a constructor');
      if (!/^[a-z][^A-Z\s/>]*-[^A-Z\s/>]*$/.test(name)) throw new DOMException(`'${name}' is not a valid custom element name.`, 'SyntaxError');
      if (definitions.has(name) || constructors.has(constructor)) throw new DOMException(`'${name}' has already been defined.`, 'NotSupportedError');
      if (options && options.extends) throw new DOMException('Extending built-in elements is not supported.', 'NotSupportedError');
      const callbacks = {}; for (const key of ['connectedCallback', 'disconnectedCallback', 'adoptedCallback', 'attributeChangedCallback']) { const f = constructor.prototype[key]; if (f !== undefined) callbacks[key] = f; }
      const observed = new Set(callbacks.attributeChangedCallback ? [...(constructor.observedAttributes || [])].map((n) => String(n).toLowerCase()) : []);
      const definition = { name, constructor, callbacks, observed, stack: [] };
      definitions.set(name, definition); constructors.set(constructor, definition);
      for (const id of native.active(0) || []) if (native.name(id) === name) upgrade(wrap(id));
      const waiting = whenDefined.get(name); if (waiting) { whenDefined.delete(name); waiting.resolve(constructor); }
    },
    get: (name) => { const d = definitions.get(String(name)); return d && d.constructor; },
    getName: (constructor) => { const d = constructors.get(constructor); return d ? d.name : null; },
    whenDefined(name) {
      const known = definitions.get(String(name)); if (known) return Promise.resolve(known.constructor);
      let waiting = whenDefined.get(name); if (!waiting) { waiting = {}; waiting.promise = new Promise((resolve) => { waiting.resolve = resolve; }); whenDefined.set(name, waiting); }
      return waiting.promise;
    },
    upgrade(root) { for (const e of listOf(native.active(root[ID]))) if (e.localName.includes('-')) upgrade(e); },
  };
  const scrollTo = (x, y) => { const top = typeof x === 'object' && x ? x.top : y; if (top === undefined) return; const before = native.scroll()[1]; native.scrollTo(0, +top || 0); if (native.scroll()[1] !== before) addTimer(hooks.scrolled, 0, false, []); };
  class Screen { } const viewportEvents = new EventTarget();
  // What Chromium browsers give every page: the old page-load timers, and the app object.
  const CHROME = (() => {
    const seconds = () => (performance.timeOrigin + performance.now()) / 1000, began = performance.timeOrigin / 1000;
    const error = (name) => new TypeError(`Error in invocation of app.${name}()`);
    return {
      loadTimes() { const now = seconds(); return { requestTime: began, startLoadTime: began, commitLoadTime: began, finishDocumentLoadTime: now, finishLoadTime: now, firstPaintTime: now, firstPaintAfterLoadTime: 0, navigationType: 'Other', wasFetchedViaSpdy: true, wasNpnNegotiated: true, npnNegotiatedProtocol: 'h2', wasAlternateProtocolAvailable: false, connectionInfo: 'h2' }; },
      csi() { const now = Date.now(); return { startE: Math.round(performance.timeOrigin), onloadT: now, pageT: performance.now(), tran: 15 }; },
      app: {
        isInstalled: false,
        InstallState: { DISABLED: 'disabled', INSTALLED: 'installed', NOT_INSTALLED: 'not_installed' },
        RunningState: { CANNOT_RUN: 'cannot_run', READY_TO_RUN: 'ready_to_run', RUNNING: 'running' },
        getDetails() { if (arguments.length) throw error('getDetails'); return null; },
        getIsInstalled() { if (arguments.length) throw error('getIsInstalled'); return false; },
        installState(callback) { if (typeof callback !== 'function') throw error('installState'); callback('not_installed'); },
        runningState() { if (arguments.length) throw error('runningState'); return 'cannot_run'; },
      },
    };
  })();
  const getter = (name, get, set) => Object.defineProperty(global, name, { get, set: set || ((value) => Object.defineProperty(global, name, { value, writable: true, configurable: true, enumerable: true })), configurable: true, enumerable: true });
  for (const name of 'WebGLRenderingContext WebGL2RenderingContext WebGLBuffer WebGLTexture WebGLProgram WebGLShader WebGLFramebuffer WebGLRenderbuffer WebGLVertexArrayObject WebGLUniformLocation WebGLSampler WebGLQuery WebGLSync WebGLTransformFeedback WebGLActiveInfo WebGLShaderPrecisionFormat WebGLContextEvent'.split(' ')) Object.defineProperty(global, name, { configurable: true, get() { return webgl().classes[name]; }, set(value) { define(global, name, value); } });
  expose({
    self: global, frames: global, parent: parentWindow || global, top: topWindow || global, opener: native.wasOpened() ? (opener = remoteWindow(-1)).self : null, frameElement: null, name: '', closed: false, document, navigator, chrome: CHROME, history, console, crypto, performance, CSS, customElements, localStorage: localArea, sessionStorage: sessionArea, devicePixelRatio: 1, isSecureContext: true, origin: location.origin, length: 0, status: '',
    screen: Object.assign(new Screen(), { colorDepth: 24, pixelDepth: 24, orientation: { type: 'landscape-primary', angle: 0, addEventListener: quiet, removeEventListener: quiet } }),
    visualViewport: Object.assign(viewportEvents, { get width() { return native.viewport()[0]; }, scale: 1, offsetLeft: 0, offsetTop: 0, pageLeft: 0 }),
    setTimeout: (f, d, ...a) => addTimer(f, d, false, a), setInterval: (f, d, ...a) => addTimer(f, d, true, a), clearTimeout: clear, clearInterval: clear,
    requestAnimationFrame: (f) => { frames.set(++frameId, f); return frameId; }, cancelAnimationFrame: (id) => { frames.delete(id); },
    requestIdleCallback: (f) => addTimer(() => f({ didTimeout: false, timeRemaining: () => 10 }), 1, false, []), cancelIdleCallback: clear,
    queueMicrotask: (f) => { Promise.resolve().then(() => { try { f(); } catch (e) { report(e); } }); },
    addEventListener: (t, f, o) => windowTarget.addEventListener(t, f, o), removeEventListener: (t, f, o) => windowTarget.removeEventListener(t, f, o), dispatchEvent: (e) => windowTarget.dispatchEvent(e),
    getComputedStyle: computedStyles, matchMedia, fetch, atob, btoa, structuredClone, scrollTo, scroll: scrollTo, scrollBy: (x, y) => scrollTo(0, native.scroll()[1] + (typeof x === 'object' ? x.top || 0 : y)), getSelection: () => selectionObject,
    alert: (m = '') => { native.dialog('alert', String(m), ''); }, confirm: (m = '') => !!native.dialog('confirm', String(m), ''), prompt: (m = '', d = '') => native.dialog('prompt', String(m), String(d ?? '')) ?? null, open: openWindow, close: () => { if (native.wasOpened()) native.windowClose(-1); }, stop: quiet, focus: quiet, blur: quiet, print: quiet, moveTo: quiet, resizeTo: quiet,
    postMessage: (data, origin, transfer) => { const ports = transferOf(origin && typeof origin === 'object' ? origin : transfer); addTimer(() => windowTarget.dispatchEvent(new MessageEvent('message', { data, origin: location.origin, source: global, ports })), 0, false, []); }, reportError: report,
    Image: function (w, h) { const i = document.createElement('img'); if (w !== undefined) i.width = w; if (h !== undefined) i.height = h; return i; }, Option: function (text = '', value) { const o = document.createElement('option'); o.text = text; if (value !== undefined) o.value = value; return o; }, Audio: function (src) { const a = document.createElement('audio'); if (src) a.src = src; return a; },
    Event, CustomEvent, UIEvent, MouseEvent, PointerEvent, WheelEvent, DragEvent, KeyboardEvent, FocusEvent, InputEvent, CompositionEvent, TouchEvent, ErrorEvent, PromiseRejectionEvent, MessageEvent, PopStateEvent, HashChangeEvent, PageTransitionEvent, StorageEvent, TransitionEvent, AnimationEvent, ProgressEvent, CloseEvent, SubmitEvent, ClipboardEvent, FileList, indexedDB, IDBFactory, IDBDatabase, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBKeyRange, IDBRequest, IDBOpenDBRequest, IDBVersionChangeEvent, DOMStringList, Clipboard, ClipboardItem, DataTransfer, DataTransferItemList, BeforeUnloadEvent, MediaQueryListEvent,
    EventTarget, FontFace, FontFaceSet, Node, Element, HTMLElement, SVGElement, CharacterData, Text, Comment, DocumentFragment, ShadowRoot, Document, Attr, NodeList, HTMLCollection, DOMTokenList, CSSStyleDeclaration, CSSStyleSheet, StyleSheet: CSSStyleSheet, CSSRule, CSSStyleRule, CSSMediaRule, CSSGroupingRule, CSSSupportsRule, CSSContainerRule, CSSLayerBlockRule, CSSLayerStatementRule, CSSFontFaceRule, CSSKeyframesRule, CSSKeyframeRule, CSSImportRule, ElementInternals, DOMMatrix, DOMMatrixReadOnly, WebKitCSSMatrix: DOMMatrix, Path2D, CanvasGradient, CanvasPattern, CanvasRenderingContext2D, OffscreenCanvas, OffscreenCanvasRenderingContext2D: CanvasRenderingContext2D, ImageBitmap, ImageData, TextMetrics, createImageBitmap, DOMRect, DOMRectReadOnly, DOMException, Range, NodeFilter, TreeWalker, DOMParser, XMLSerializer, MutationObserver, ResizeObserver, IntersectionObserver, PerformanceObserver, MessageChannel, MessagePort, BroadcastChannel, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, AbortSignal, Headers, Request, Response, Blob, File, FormData, ReadableStream, ReadableStreamDefaultReader, ReadableStreamBYOBReader, ReadableStreamDefaultController, WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController, TransformStream, TransformStreamDefaultController, TextDecoderStream, TextEncoderStream, CountQueuingStrategy, ByteLengthQueuingStrategy, XMLHttpRequest, WebSocket, EventSource, Storage, History, Location, MediaQueryList, Navigator, Screen,
  });
  if (native.speechAvailable()) { for (const [name, value] of Object.entries({ SpeechRecognition, SpeechRecognitionEvent, SpeechRecognitionErrorEvent, SpeechGrammarList: class { addFromString() { } addFromURI() { } } })) { define(global, name, value); define(global, 'webkit' + name, value); } }
  // A worker has no window: what is the window's is taken away from it further on.
  if (!WORKER) {
  Object.defineProperty(global, 'window', { value: global, enumerable: true });
  Object.defineProperty(global, 'length', { configurable: true, get: () => document.querySelectorAll('iframe').length });
  for (let i = 0; i < 10; i++) Object.defineProperty(global, i, { configurable: true, get: () => { const n = frameList()[i]; return n ? frameWindow(n) : undefined; } });
  // Elements are reachable from the window by id, behind everything that is really there.
  class Window extends EventTarget { }
  define(global, 'Window', Window);
  Object.setPrototypeOf(global, new Proxy(Window.prototype, {
    has: (t, name) => name in t || (typeof name === 'string' && native.byId(0, name) >= 0 && native.byId(0, name) !== null),
    get: (t, name, self) => name in t || typeof name !== 'string' ? Reflect.get(t, name, self) : wrap(native.byId(0, name)) || undefined,
    set: (t, name, value, self) => Reflect.defineProperty(self, name, { value, writable: true, enumerable: true, configurable: true }),
  }));
  }
  getter('location', () => location, (v) => { location.href = v; });
  getter('innerWidth', () => native.viewport()[0]); getter('innerHeight', () => native.viewport()[1]); getter('outerWidth', () => native.display()[8]); getter('outerHeight', () => native.display()[9]);
  for (const n of ['scrollX', 'pageXOffset']) getter(n, () => native.scroll()[0]); for (const n of ['scrollY', 'pageYOffset']) getter(n, () => native.scroll()[1]); for (const n of ['screenX', 'screenLeft']) getter(n, () => native.display()[6]); for (const n of ['screenY', 'screenTop']) getter(n, () => native.display()[7]); getter('devicePixelRatio', () => native.display()[10]);
  Object.defineProperty(viewportEvents, 'height', { get: () => native.viewport()[1] });
  addHandlers(global, [...HANDLED, 'beforeunload', 'hashchange', 'message', 'online', 'offline', 'pagehide', 'pageshow', 'popstate', 'storage', 'unhandledrejection', 'rejectionhandled', 'unload'], () => windowTarget);

  // ---- Being a browser ----
  {
  // What every browser has: its objects belong to interfaces of their own names, and it says
  // what screen and window it is in.
  const brand = (name, object, parent) => {
    const Interface = { [name]: function () { throw new TypeError('Illegal constructor'); } }[name];
    if (parent) Object.setPrototypeOf(Interface.prototype, parent.prototype);
    Object.defineProperty(Interface.prototype, Symbol.toStringTag, { value: name, configurable: true });
    if (object) Object.setPrototypeOf(object, Interface.prototype);
    define(global, name, Interface);
    return Interface;
  };
  Object.defineProperty(Screen.prototype, Symbol.toStringTag, { value: 'Screen', configurable: true }); define(global, 'Screen', Screen);
  for (const [name, at] of Object.entries({ width: 0, height: 1, availLeft: 2, availTop: 3, availWidth: 4, availHeight: 5 })) {
    Object.defineProperty(Screen.prototype, name, { get() { return native.display()[at]; }, configurable: true, enumerable: true });
  }
  brand('Crypto', crypto);
  if (crypto.subtle) brand('SubtleCrypto', crypto.subtle);
  brand('CryptoKey', null);
  brand('ScreenOrientation', global.screen.orientation, EventTarget);
  brand('VisualViewport', global.visualViewport, EventTarget);
  const BarProp = brand('BarProp', null);
  Object.defineProperty(BarProp.prototype, 'visible', { get: () => true, configurable: true, enumerable: true });
  for (const name of ['toolbar', 'menubar', 'locationbar', 'personalbar', 'scrollbars', 'statusbar']) define(global, name, Object.create(BarProp.prototype));
  getter('clientInformation', () => navigator);
  define(global, 'crossOriginIsolated', false);
  define(global, 'Selection', selectionObject.constructor);
  // Permissions, and what is known of each.
  const PermissionStatus = brand('PermissionStatus', null, EventTarget);
  const permissions = navigator.permissions, ask = permissions.query;
  permissions.query = function query(what) { return ask(what).then((status) => Object.setPrototypeOf(status, PermissionStatus.prototype)); };
  brand('Permissions', permissions);
  // Notifications are not shown, which is said the way browsers say it.
  class Notification extends EventTarget {
    constructor(title) { super(); if (!arguments.length) throw new TypeError("Failed to construct 'Notification': 1 argument required."); throw new TypeError("Failed to construct 'Notification': permission has not been granted."); }
    static get permission() { return 'denied'; }
    static get maxActions() { return 2; }
    static requestPermission(done) { const answer = Promise.resolve('denied'); if (typeof done === 'function') answer.then(done); return answer; }
  }
  define(global, 'Notification', Notification);
  // The browser shows PDFs itself, which pages learn the way the HTML standard says: from a
  // fixed list of plugins that every such browser gives.
  const Plugin = brand('Plugin', null), PluginArray = brand('PluginArray', null), MimeType = brand('MimeType', null), MimeTypeArray = brand('MimeTypeArray', null);
  const listOf = (Kind, items, named) => {
    const list = Object.create(Kind.prototype);
    items.forEach((item, index) => Object.defineProperty(list, index, { value: item, enumerable: true }));
    for (const item of items) if (named(item)) Object.defineProperty(list, named(item), { value: item });
    Object.defineProperties(list, {
      length: { value: items.length }, item: { value: function item(index) { return items[index >>> 0] ?? null; } },
      namedItem: { value: function namedItem(name) { return items.find((item) => named(item) === String(name)) ?? null; } },
      [Symbol.iterator]: { value: function* values() { yield* items; } },
    });
    return list;
  };
  const pdfTypes = ['application/pdf', 'text/pdf'].map((type) => Object.assign(Object.create(MimeType.prototype), { type, suffixes: 'pdf', description: 'Portable Document Format' }));
  const plugins = ['PDF Viewer', 'Chrome PDF Viewer', 'Chromium PDF Viewer', 'Microsoft Edge PDF Viewer', 'WebKit built-in PDF'].map((name) => {
    const plugin = Object.assign(Object.create(Plugin.prototype), { name, filename: 'internal-pdf-viewer', description: 'Portable Document Format' });
    pdfTypes.forEach((type, index) => Object.defineProperty(plugin, index, { value: type, enumerable: true }));
    Object.defineProperty(plugin, 'length', { value: pdfTypes.length });
    return plugin;
  });
  for (const type of pdfTypes) type.enabledPlugin = plugins[0];
  const pluginList = listOf(PluginArray, plugins, (plugin) => plugin.name);
  Object.defineProperty(pluginList, 'refresh', { value: function refresh() { } });
  const typeList = listOf(MimeTypeArray, pdfTypes, (type) => type.type);
  for (const [name, value] of Object.entries({ plugins: pluginList, mimeTypes: typeList, pdfViewerEnabled: true })) {
    Object.defineProperty(Navigator.prototype, name, { get: () => value, configurable: true, enumerable: true });
  }
  Object.defineProperty(Navigator.prototype, 'hardwareConcurrency', { get: () => native.cores(), configurable: true, enumerable: true });
  // Performance: the page's own timeline, beginning with how it was loaded.
  const Performance = brand('Performance', performance, EventTarget);
  const PerformanceEntry = brand('PerformanceEntry', null);
  const PerformanceMark = brand('PerformanceMark', null, PerformanceEntry), PerformanceMeasure = brand('PerformanceMeasure', null, PerformanceEntry);
  const PerformanceResourceTiming = brand('PerformanceResourceTiming', null, PerformanceEntry);
  const PerformanceNavigationTiming = brand('PerformanceNavigationTiming', null, PerformanceResourceTiming);
  brand('PerformancePaintTiming', null, PerformanceEntry);
  const moments = { interactive: 0, loaded: 0, complete: 0 };
  document.addEventListener('DOMContentLoaded', () => { moments.interactive = moments.loaded = native.now(); });
  windowTarget.addEventListener('load', () => { moments.complete = native.now(); });
  const entry = (Kind, fields) => { const made = Object.create(Kind.prototype); for (const [name, value] of Object.entries(fields)) Object.defineProperty(made, name, typeof value === 'function' ? { get: value, enumerable: true } : { value, enumerable: true }); made.toJSON = function toJSON() { return Object.fromEntries(Object.keys(fields).map((name) => [name, made[name]])); }; return made; };
  const navigation = entry(PerformanceNavigationTiming, {
    name: location.href, entryType: 'navigation', startTime: 0, initiatorType: 'navigation', nextHopProtocol: 'h2', type: 'navigate', redirectCount: 0,
    workerStart: 0, redirectStart: 0, redirectEnd: 0, fetchStart: 0, domainLookupStart: 0, domainLookupEnd: 0, connectStart: 0, connectEnd: 0, secureConnectionStart: 0,
    requestStart: 0, responseStart: 0, responseEnd: 0, transferSize: 0, encodedBodySize: 0, decodedBodySize: 0, unloadEventStart: 0, unloadEventEnd: 0,
    domInteractive: () => moments.interactive, domContentLoadedEventStart: () => moments.loaded, domContentLoadedEventEnd: () => moments.loaded,
    domComplete: () => moments.complete, loadEventStart: () => moments.complete, loadEventEnd: () => moments.complete, duration: () => moments.complete,
  });
  const timeline = [navigation];
  const kept = (type) => timeline.filter((made) => !type || made.entryType === type);
  Object.assign(performance, {
    getEntries: () => kept(), getEntriesByType: (type) => kept(String(type)), getEntriesByName: (name, type) => kept(type).filter((made) => made.name === String(name)),
    mark: (name, options = {}) => { const made = entry(PerformanceMark, { name: String(name), entryType: 'mark', startTime: options.startTime ?? native.now(), duration: 0, detail: options.detail ?? null }); timeline.push(made); return made; },
    measure: (name, start, end) => {
      const at = (mark, fallback) => typeof mark === 'number' ? mark : (kept('mark').filter((made) => made.name === mark).pop()?.startTime ?? fallback);
      const from = at(typeof start === 'object' && start ? start.start : start, 0), to = at(typeof start === 'object' && start ? start.end : end, native.now());
      const made = entry(PerformanceMeasure, { name: String(name), entryType: 'measure', startTime: from, duration: to - from, detail: null }); timeline.push(made); return made;
    },
    clearMarks: (name) => { for (let i = timeline.length - 1; i >= 0; i--) if (timeline[i].entryType === 'mark' && (name === undefined || timeline[i].name === name)) timeline.splice(i, 1); },
    clearMeasures: (name) => { for (let i = timeline.length - 1; i >= 0; i--) if (timeline[i].entryType === 'measure' && (name === undefined || timeline[i].name === name)) timeline.splice(i, 1); },
    toJSON: () => ({ timeOrigin: performance.timeOrigin, timing: performance.timing, navigation: performance.navigation }),
  });
  if (!performance.navigation) performance.navigation = { type: 0, redirectCount: 0 };
  // Reading files and other blobs, as pages did before blobs could read themselves.
  class FileReader extends EventTarget {
    constructor() { super(); this.readyState = 0; this.result = null; this.error = null; this._run = 0; for (const n of ['onloadstart', 'onprogress', 'onload', 'onabort', 'onerror', 'onloadend']) this[n] = null; }
    _read(blob, how) {
      if (this.readyState === 1) throw new DOMException('The object is already busy reading Blobs.', 'InvalidStateError');
      if (!(blob instanceof Blob)) throw new TypeError("Failed to execute 'read' on 'FileReader': parameter 1 is not of type 'Blob'.");
      const run = ++this._run; this.readyState = 1; this.result = null; this.error = null;
      const tell = (type) => { const event = new ProgressEvent(type, { lengthComputable: true, loaded: blob.size, total: blob.size }); this.dispatchEvent(event); if (typeof this['on' + type] === 'function') this['on' + type].call(this, event); };
      addTimer(() => tell('loadstart'), 0, false, []);
      blob.arrayBuffer().then((buffer) => {
        if (run !== this._run) return;
        const bytes = new Uint8Array(buffer);
        this.result = how === 'buffer' ? buffer : how === 'text' ? new TextDecoder(this._encoding || 'utf-8').decode(bytes)
          : how === 'binary' ? Array.from(bytes, (b) => String.fromCharCode(b)).join('')
          : `data:${blob.type || 'application/octet-stream'};base64,${btoa(Array.from(bytes, (b) => String.fromCharCode(b)).join(''))}`;
        this.readyState = 2; tell('progress'); tell('load'); tell('loadend');
      }, (error) => { if (run !== this._run) return; this.readyState = 2; this.error = error; tell('error'); tell('loadend'); });
    }
    readAsArrayBuffer(blob) { this._read(blob, 'buffer'); }
    readAsText(blob, encoding) { this._encoding = encoding; this._read(blob, 'text'); }
    readAsDataURL(blob) { this._read(blob, 'url'); }
    readAsBinaryString(blob) { this._read(blob, 'binary'); }
    abort() { if (this.readyState !== 1) return; this._run++; this.readyState = 2; this.result = null; const event = new ProgressEvent('abort'); this.dispatchEvent(event); if (typeof this.onabort === 'function') this.onabort(event); }
  }
  Object.assign(FileReader, { EMPTY: 0, LOADING: 1, DONE: 2 });
  define(global, 'FileReader', FileReader);
  }

  // ---- Input ----
  // What someone picks for a field: files, a date or a colour. Returns whether it is one that is picked for.
  const picked = (field, value, many) => { if (many) { prop(field).files = value; native.setValue(field[ID], fileNames(value)); } else { field.value = value; } field.dispatchEvent(new Event('input', { bubbles: true, composed: true })); field.dispatchEvent(new Event('change', { bubbles: true })); };
  const pick = (field) => {
    if (field.localName !== 'input' || field.disabled || field.readOnly) return false;
    const type = field.type;
    if (type === 'file') {
      const list = native.chooseFiles(field.accept || '', field.multiple, field.webkitdirectory) || [];
      if (!list.length) { field.dispatchEvent(new Event('cancel', { bubbles: true })); return true; }
      const files = []; for (let i = 0; i < list.length; i += 3) { const bytes = native.readChosen(i / 3); if (!bytes) continue; const name = list[i]; files.push(new File([bytes], name, { type: typeOfName(name), lastModified: +list[i + 1] })); }
      picked(field, new FileList(files), true); return true;
    }
    if (/^(date|time|datetime-local|month|week)$/.test(type)) { const value = native.pickDate(type, field.value); if (value !== null && value !== undefined && value !== field.value) picked(field, value); return true; }
    if (type === 'color') { const value = native.pickColor(field.value || '#000000'); if (value && value !== field.value) picked(field, value); return true; }
    return false;
  };
  const fileNames = (list) => list.length > 1 ? list.length + ' files' : list.length ? list[0].name : '';
  const typeOfName = (name) => ({ pdf: 'application/pdf', png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', svg: 'image/svg+xml', txt: 'text/plain', md: 'text/markdown', markdown: 'text/markdown', csv: 'text/csv', json: 'application/json', html: 'text/html', yaml: 'application/yaml', yml: 'application/yaml', mp3: 'audio/mpeg', m4a: 'audio/mp4', wav: 'audio/wav', mp4: 'video/mp4', mov: 'video/quicktime', zip: 'application/zip', doc: 'application/msword', docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document', xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', pptx: 'application/vnd.openxmlformats-officedocument.presentationml.presentation' })[(name.split('.').pop() || '').toLowerCase()] || '';
  // Saves what a link leads to, as its `download` attribute asks.
  const download = (link) => {
    const href = link.href, given = link.getAttribute('download'), name = given || decodeURIComponent((href.split(/[?#]/)[0].split('/').pop()) || '') || 'download';
    const bytes = localBytes(href);
    if (bytes) return native.download(name, bytes);
    if (/^https?:/.test(href)) return native.download(given || '', href);
    return false;
  };
  const activateClick = (target, init) => {
    const box = target.closest('input[type=checkbox], input[type=radio]') && target.localName === 'input' ? target : null, before = box && box.checked;
    if (box && !box.disabled) Object.getOwnPropertyDescriptor(Input.prototype, 'checked').set.call(box, box.type === 'radio' ? true : !before);
    const go = target.dispatchEvent(new PointerEvent('click', { bubbles: true, cancelable: true, composed: true, detail: 1, view: global, ...init }));
    if (box) { if (!go) box.checked = before; else if (box.checked !== before) { box.dispatchEvent(new Event('input', { bubbles: true })); box.dispatchEvent(new Event('change', { bubbles: true })); } return false; }
    if (!go) return false;
    const menu = target.closest('select');
    const chosen = menu && !menu.multiple && !menu.disabled ? native.chooseOption(menu[ID]) : undefined;
    if (typeof chosen === 'number') { const i = chosen; if (i >= 0 && i !== menu.selectedIndex && menu.options[i] && !menu.options[i].disabled) { menu.selectedIndex = i; menu.dispatchEvent(new Event('input', { bubbles: true, composed: true })); menu.dispatchEvent(new Event('change', { bubbles: true })); } return false; }
    if (menu && !menu.multiple && !menu.disabled) { const options = menu.options; for (let n = 1; n <= options.length; n++) { const i = (menu.selectedIndex + n) % options.length; if (!options[i].disabled) { if (i !== menu.selectedIndex) { menu.selectedIndex = i; menu.dispatchEvent(new Event('input', { bubbles: true, composed: true })); menu.dispatchEvent(new Event('change', { bubbles: true })); } break; } } return false; }
    const label = target.closest('label'), control = label && label.control;
    if (control && !control.contains(target)) { control.focus(); if (/^(checkbox|radio)$/.test(control.type)) { activateClick(control, init); return false; } }
    const summary = target.closest('summary'); if (summary && summary.parentElement && summary.parentElement.localName === 'details') { const d = summary.parentElement; d.open = !d.open; d.dispatchEvent(new Event('toggle')); return false; }
    const button = target.closest('button, input[type=submit], input[type=image]');
    if (button && !button.disabled && button.form && button.type !== 'button') { if (button.type === 'reset') button.form.reset(); else button.form.requestSubmit(button); return false; }
    const field = target.closest('input'); if (field && pick(field)) return false;
    if (label && control && control.localName === 'input' && pick(control)) return false;
    let link = target.closest('a[href]');
    if (link && link.hasAttribute('download')) { download(link); return false; }
    for (let root = target.getRootNode(); !link && root instanceof ShadowRoot; root = root.host.getRootNode()) link = root.host.closest('a[href]');
    if (link && link.getAttribute('href').startsWith('#')) { go2(link); return false; }
    if (link && /^javascript:/i.test(link.getAttribute('href'))) return false;
    return true;
  };
  const go2 = (link) => go(link.href);
  const interactive = (n) => { for (; n; ) { const found = n.closest('a[href], button, input, select, textarea, [tabindex], [contenteditable]'); if (found) return found; const root = n.getRootNode(); n = root instanceof ShadowRoot ? root.host : null; } return null; };

  // What the pointer is over, and what it was pressed on.
  let under = null, pressed = null;
  const element_ = (id) => { let n = id === null || id < 0 ? null : wrap(id); if (n && n.nodeType !== 1) n = n.parentElement || (n.parentNode instanceof ShadowRoot ? n.parentNode.host : null); return n; };
  const mouseInit = (clientX, clientY, extra) => { const [sx, sy] = native.scroll(); return { bubbles: true, cancelable: true, composed: true, clientX, clientY, screenX: clientX, screenY: clientY, pageX: clientX + sx, pageY: clientY + sy, view: global, pointerId: 1, pointerType: 'mouse', isPrimary: true, ...extra }; };
  const around = (n) => { const list = []; for (; n; n = n.parentElement || (n.getRootNode() instanceof ShadowRoot ? n.getRootNode().host : null)) list.push(n); return list; };
  const pointAt = (id, x, y, buttons) => {
    const target = element_(id), before = under && under.isConnected ? under : null, init = mouseInit(x, y, { buttons });
    const fire = (n, name, extra) => { n.dispatchEvent(new PointerEvent('pointer' + name, { ...init, ...extra })); n.dispatchEvent(new MouseEvent('mouse' + name, { ...init, ...extra })); };
    if (target !== before) {
      under = target; const was = around(before), is = around(target), quiet = { bubbles: false, cancelable: false };
      if (before) { fire(before, 'out', { relatedTarget: target }); for (const n of was) if (!is.includes(n)) fire(n, 'leave', { ...quiet, relatedTarget: target }); }
      if (target) { fire(target, 'over', { relatedTarget: before }); for (const n of is.reverse()) if (!was.includes(n)) fire(n, 'enter', { ...quiet, relatedTarget: before }); }
    }
    if (target && target.isConnected) fire(target, 'move', {});
    return target;
  };

  // ---- Workers ----
  // Each runs on a thread of its own, and hears from its page only in messages.
  const WORKER_ID = Symbol('worker');
  const workersById = new Map();
  class Worker extends EventTarget {
    constructor(url, options = {}) {
      super();
      if (url === undefined) throw new TypeError("Failed to construct 'Worker': 1 argument required, but only 0 present.");
      const absolute = new URL(String(url), document.baseURI).href;
      const bytes = localBytes(absolute);
      const fail = () => new DOMException(`Failed to construct 'Worker': Script at '${absolute}' cannot be accessed from origin '${location.origin}'.`, 'SecurityError');
      if (bytes === null) throw fail();
      const source = bytes === undefined ? null : new TextDecoder().decode(bytes);
      const id = native.workerStart(absolute, source, !!options && options.type === 'module', String(options && options.name || ''));
      if (id === null || id === undefined) throw fail();
      this[WORKER_ID] = id; workersById.set(id, this);
    }
    postMessage(message) { if (this[WORKER_ID] !== null) native.workerPost(this[WORKER_ID], pack(message)); }
    terminate() { const id = this[WORKER_ID]; if (id === null) return; native.workerTerminate(id); workersById.delete(id); this[WORKER_ID] = null; }
  }
  addHandlers(Worker.prototype, ['message', 'messageerror', 'error']);
  define(global, 'Worker', Worker);

  // What a worker's global scope has: what is not about a document, and its own ways to talk
  // to its page.
  const becomeWorker = () => {
    const KEEP = new Set(('self globalThis console navigator fetch setTimeout setInterval clearTimeout clearInterval queueMicrotask structuredClone atob btoa '
      + 'reportError requestAnimationFrame cancelAnimationFrame crypto performance indexedDB origin isSecureContext crossOriginIsolated addEventListener '
      + 'removeEventListener dispatchEvent EventTarget Event CustomEvent ErrorEvent MessageEvent PromiseRejectionEvent ProgressEvent CloseEvent DOMException '
      + 'AbortController AbortSignal Blob File FileReader FileList FormData Headers Request Response URL URLSearchParams TextEncoder TextDecoder WebSocket '
      + 'EventSource XMLHttpRequest XMLHttpRequestEventTarget XMLHttpRequestUpload BroadcastChannel MessageChannel MessagePort Worker OffscreenCanvas '
      + 'OffscreenCanvasRenderingContext2D ImageData ImageBitmap createImageBitmap Path2D CanvasGradient CanvasPattern TextMetrics DOMStringList '
      + 'ByteLengthQueuingStrategy CountQueuingStrategy Notification Permissions PermissionStatus Crypto SubtleCrypto CryptoKey FontFace Navigator').split(' '));
    const keep = (name) => typeof name !== 'string' || BUILT_IN.has(name) || KEEP.has(name)
      || /^(IDB|WebGL|Readable|Writable|Transform|Performance|DOMMatrix|DOMPoint|DOMRect|TextEncoder|TextDecoder)/.test(name);
    for (const name of Reflect.ownKeys(global)) if (!keep(name)) { try { delete global[name]; } catch (_) { /* what cannot go stays */ } }
    class WorkerLocation { toString() { return this.href; } }
    for (const key of ['href', 'origin', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
      Object.defineProperty(WorkerLocation.prototype, key, { get() { return new URL(location.href)[key]; }, enumerable: true, configurable: true });
    }
    class WorkerGlobalScope extends EventTarget { }
    class DedicatedWorkerGlobalScope extends WorkerGlobalScope { }
    Object.setPrototypeOf(global, DedicatedWorkerGlobalScope.prototype);
    const decoder = new TextDecoder();
    expose({
      self: global, location: new WorkerLocation(), name: native.workerName() || '', WorkerGlobalScope, DedicatedWorkerGlobalScope, WorkerLocation,
      WorkerNavigator: Object.getPrototypeOf(navigator).constructor,
      postMessage: (message) => native.workerReply(pack(message)),
      close: () => native.workerClose(),
      importScripts: (...urls) => {
        for (const url of urls) {
          const absolute = new URL(String(url), location.href).href, local = localBytes(absolute);
          const source = local === undefined ? native.importScript(absolute) : local === null ? null : decoder.decode(local);
          if (source === null || source === undefined) throw new DOMException(`Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '${absolute}' failed to load.`, 'NetworkError');
          (0, eval)(source);
        }
      },
    });
    addHandlers(global, ['message', 'messageerror', 'error', 'unhandledrejection', 'rejectionhandled', 'online', 'offline', 'languagechange'], () => windowTarget);
  };

  const hooks = {
    timers: (now) => runOneTimer(now),
    frame(now) {
      let worked = false;
      for (const w of [...fontWaiters]) if (w.test()) { fontWaiters.delete(w); w.resolve(); worked = true; if (!fontWaiters.size) { const e = new Event('loadingdone'); e.fontfaces = []; fontSet.dispatchEvent(e); } }
      if (frames.size) { const due = frames; frames = new Map(); worked = true; for (const f of due.values()) try { f.call(global, now); } catch (e) { report(e); } }
      for (const observer of [...layoutObservers]) worked = observer._check() || worked;
      if (contexts.size) worked = showAll() || worked;
      return worked;
    },
    fetched(id, status, url, headers) {
      const entry = fetches.get(id); if (!entry) return;
      if (!status) { fetches.delete(id); entry.reject(new TypeError('Failed to fetch')); return; }
      const pairs = []; for (let i = 0; i < headers.length; i += 2) if (!/^set-cookie/.test(headers[i])) pairs.push([headers[i], headers[i + 1]]);
      const response = new Response(null, { status, headers: pairs }); response.url = url; response.type = 'cors';
      if (!(entry.method === 'HEAD' || status === 204 || status === 205 || status === 304)) response._stream = new ReadableStream({ start(c) { entry.stream = c; }, cancel() { fetches.delete(id); native.fetchStop(id); } });
      entry.resolve(response);
    },
    fetchPart(id, bytes) { const entry = fetches.get(id); if (entry && entry.stream) entry.stream.enqueue(bytes); },
    fetchEnd(id, fine) { const entry = fetches.get(id); fetches.delete(id); if (!entry || !entry.stream) return; if (fine) entry.stream.close(); else entry.stream.error(new TypeError('network error')); },
    pictured(id, own) { const node = wrap(id); if (node) { const p = prop(node); p.clean = own || !!p.cross; } },
    notify(id, type) { const node = wrap(id); if (node) { prop(node).loaded = type === 'load'; prop(node).failed = type === 'error'; node.dispatchEvent(new Event(type)); } },
    currentScript(id) { flushWritten(true); written = null; currentScript = id === null ? null : wrap(id); },
    failed(message, filename) { try { windowTarget.dispatchEvent(new ErrorEvent('error', { message: message.split('\n')[0], filename, error: new Error(message), cancelable: true })); } catch (_) { /* nothing more to do */ } },
    rejected(reason) { const event = new PromiseRejectionEvent('unhandledrejection', { reason, promise: Promise.resolve(), cancelable: true }); return !windowTarget.dispatchEvent(event); },
    ready(state) {
      if (state === 'parsed') { document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true })); return; }
      readyState = state; document.dispatchEvent(new Event('readystatechange'));
      if (state === 'complete') { windowTarget.dispatchEvent(new Event('load')); windowTarget.dispatchEvent(new PageTransitionEvent('pageshow')); }
    },
    blur() { moveFocus(null); },
    canTravel: (delta) => position + delta in entries,
    socketOpened(id, protocol) { const socket = sockets.get(id); if (socket && socket._state === 0) { socket._state = 1; socket._protocol = protocol; socket.dispatchEvent(new Event('open')); } },
    socketMessage(id, data) {
      const socket = sockets.get(id); if (!socket || socket._state !== 1) return;
      if (typeof data !== 'string') data = socket.binaryType === 'arraybuffer' ? data.slice().buffer : new Blob([data]);
      socket.dispatchEvent(new MessageEvent('message', { data, origin: new URL(socket._url).origin }));
    },
    socketClosed,
    stored(key, oldValue, newValue, url) { windowTarget.dispatchEvent(new StorageEvent('storage', { key, oldValue, newValue, url, storageArea: localArea })); },
    travel(delta) { if (!entries[position + delta]) return false; travel(delta); return true; },
    scrolled() { document.dispatchEvent(new Event('scroll', { bubbles: true })); },
    elementScrolled(id) { const node = wrap(id); if (node) node.dispatchEvent(new Event('scroll')); },
    resized() {
      windowTarget.dispatchEvent(new Event('resize')); viewportEvents.dispatchEvent(new Event('resize'));
      for (const ref of queries) { const q = ref.deref(); if (!q) { queries.delete(ref); continue; } const now = q.matches; if (now !== q._last) { q._last = now; q.dispatchEvent(new MediaQueryListEvent('change', { media: q.media, matches: now })); } }
    },
    moved(id, clientX, clientY, buttons) { pointAt(id, clientX, clientY, buttons); },
    press(id, clientX, clientY, detail, shiftKey) {
      const target = pointAt(id, clientX, clientY, 1) || document.documentElement, init = mouseInit(clientX, clientY, { shiftKey }); pressed = target; if (!target) return true;
      target.dispatchEvent(new PointerEvent('pointerdown', { ...init, buttons: 1, pressure: 0.5 }));
      const go = target.isConnected ? target.dispatchEvent(new MouseEvent('mousedown', { ...init, buttons: 1, detail })) : true;
      if (go) moveFocus(interactive(target) || null);
      return go;
    },
    release(id, clientX, clientY, detail) {
      const target = element_(id) || document.documentElement, init = mouseInit(clientX, clientY, {}), from = pressed; pressed = null; if (!target) return false;
      target.dispatchEvent(new PointerEvent('pointerup', init)); target.dispatchEvent(new MouseEvent('mouseup', { ...init, detail }));
      // A click happens on what both the press and the release were in.
      let both = from; while (both && both !== target && !both.contains(target)) both = both.parentElement;
      if (!both || !both.isConnected || both.matches(':disabled')) return false;
      const go = activateClick(both, { ...init, detail });
      if (detail === 2 && both.isConnected) both.dispatchEvent(new MouseEvent('dblclick', { ...init, detail }));
      return go;
    },
    click(id, clientX, clientY) { hooks.press(id, clientX, clientY, 1, false); return pressed ? hooks.release(id, clientX, clientY, 1) : true; },
    heard(id, ...parts) { const speech = speeches.get(id); if (speech) speech._heard(...parts); },
    message(data, origin, from) {
      const node = from >= 0 ? wrap(from) : null, source = node ? frameWindow(node) : parentWindow;
      if (!data.startsWith(PORT_MARK)) { windowTarget.dispatchEvent(new MessageEvent('message', { data: unpack(data), origin, source })); return; }
      let sent; try { sent = JSON.parse(data.slice(PORT_MARK.length)); } catch (_) { return; }
      const ports = takePorts(sent.p, from >= 0 ? ['frame', from] : ['parent', -1]);
      if (sent.c === null) windowTarget.dispatchEvent(new MessageEvent('message', { data: unpack(sent.d), origin, source, ports }));
      else { const port = farPorts.get(String(sent.c)); if (port) port._arrive(new MessageEvent('message', { data: unpack(sent.d), ports })); }
    },
    idbAsked(name) { for (const db of [...connections].filter((db) => db.name === name && !db._closed)) db.dispatchEvent(new IDBVersionChangeEvent('versionchange', { oldVersion: db.version, newVersion: null })); },
    told(data, origin, from) { const known = from >= 0 ? openWindows.get(from) : opener; windowTarget.dispatchEvent(new MessageEvent('message', { data: unpack(data), origin, source: known ? known.self : null })); },
    windowClosed(id) { const known = openWindows.get(id); if (known) { known.seen.closed = true; openWindows.delete(id); } },
    pasted(id, text) { const waiting = pastes.get(id); pastes.delete(id); if (!waiting) return; if (text === null) waiting.reject(new DOMException('Reading the clipboard was not allowed.', 'NotAllowedError')); else waiting.resolve(text); },
    copying,
    pasting(text) { const data = new DataTransfer(); data.setData('text/plain', text); const target = document.deepActive() || document.body || document; return target.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, composed: true, clipboardData: data })); },
    moveFocus(id) { moveFocus(element_(id)); },
    selectStart(id) { const n = element_(id); return !n || n.dispatchEvent(new Event('selectstart', { bubbles: true, cancelable: true, composed: true })); },
    selected() { document.dispatchEvent(new Event('selectionchange')); const a = document.deepActive(); if (a) a.dispatchEvent(new Event('selectionchange', { bubbles: true })); },
    key(key, held) {
      const target = document.deepActive() || document.body, codes = { Enter: 13, Escape: 27, Tab: 9, Backspace: 8, ' ': 32, ArrowUp: 38, ArrowDown: 40, ArrowLeft: 37, ArrowRight: 39, Delete: 46, Home: 36, End: 35, PageUp: 33, PageDown: 34 }, code = codes[key] || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0);
      const init = { key, code: key.length === 1 && /[a-z]/i.test(key) ? 'Key' + key.toUpperCase() : key, keyCode: code, which: code, bubbles: true, cancelable: true, composed: true, shiftKey: !!(held & 1), ctrlKey: !!(held & 2), altKey: !!(held & 4), metaKey: !!(held & 8) };
      const go = target.dispatchEvent(new KeyboardEvent('keydown', init)); target.dispatchEvent(new KeyboardEvent('keyup', init));
      if (go && key === 'Enter' && target.localName === 'input' && target.form) { const button = [...target.form.elements].find((e) => e.localName === 'button' ? e.type === 'submit' : /^(submit|image)$/.test(e.type)); if (!button) target.form.requestSubmit(); else if (!button.disabled) activateClick(button, { bubbles: true, cancelable: true, composed: true }); return false; }
      if (go && target !== document.body) {
        const pressable = target.closest('button, summary, input[type=submit], input[type=button], input[type=reset], input[type=image], input[type=checkbox], input[type=radio]') === target;
        if (key === 'Enter' && (pressable && !/^(checkbox|radio)$/.test(target.type) || target.matches('a[href]'))) { target.click(); return false; }
        if (key === ' ' && pressable) { target.click(); return false; }
        const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[key];
        if (step && target.localName === 'select' && !target.multiple) { for (let i = target.selectedIndex + step; i >= 0 && i < target.options.length; i += step) if (!target.options[i].disabled) { target.selectedIndex = i; target.dispatchEvent(new Event('input', { bubbles: true, composed: true })); target.dispatchEvent(new Event('change', { bubbles: true })); break; } return false; }
        if (key === ' ' && target.localName === 'select') { activateClick(target, {}); return false; }
        if (step && target.matches('input[type=radio]') && target.name) { const all = [...(target.form || document).querySelectorAll(`input[type=radio][name="${CSS.escape(target.name)}"]`)].filter((r) => !r.disabled && r.form === target.form), next = all[(all.indexOf(target) + step + all.length) % all.length]; if (next && next !== target) { moveFocus(next); activateClick(next, {}); } return false; }
      }
      return go;
    },
    typed(id, text, inputType, data, start, end) {
      const field = wrap(id); if (!field || field.matches(':disabled') || field.readOnly) return;
      if (!field.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: true, composed: true, inputType, data }))) return;
      const proto = field.localName === 'textarea' ? TextArea.prototype : Input.prototype;
      // Past any wrapper a framework put on the instance, as real typing is.
      Object.getOwnPropertyDescriptor(proto, 'value').set.call(field, text);
      if (start >= 0) native.select(id, start, end);
      field.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType, data }));
      hooks.selected();
    },
    inspect(id) { define(global, '$0', id < 0 ? undefined : wrap(id)); },
    evaluate(source) { try { return ['ok', format((0, eval)(source))]; } catch (e) { return ['error', e && e.stack || String(e)]; } },
    // What a page's workers said, and what a worker's page said.
    workerNews(id, kind, text) {
      const worker = workersById.get(id); if (!worker) return;
      if (kind === 'message') {
        let data; try { data = unpack(text); } catch (_) { worker.dispatchEvent(new MessageEvent('messageerror')); return; }
        worker.dispatchEvent(new MessageEvent('message', { data }));
        return;
      }
      if (worker.dispatchEvent(new ErrorEvent('error', { message: text, cancelable: true }))) native.log('error: worker: ' + text);
    },
    mediaNews,
    workerMessage(text) {
      let data; try { data = unpack(text); } catch (_) { windowTarget.dispatchEvent(new MessageEvent('messageerror')); return; }
      windowTarget.dispatchEvent(new MessageEvent('message', { data }));
    },
  };
  if (WORKER) becomeWorker();
  for (const name of ['blur', 'scrolled', 'elementScrolled', 'resized', 'moved', 'press', 'release', 'click', 'copying', 'pasting', 'moveFocus', 'selectStart', 'selected', 'key', 'typed']) {
    const heard = hooks[name]; hooks[name] = (...args) => { const was = trusting; trusting = true; try { return heard(...args); } finally { trusting = was; } };
  }
  // Doing something on the page lets what it plays have sound.
  for (const name of ['press', 'key']) { const heard = hooks[name]; hooks[name] = (...args) => { gestured = performance.now(); return heard(...args); }; }
  // What is played stops once its element leaves the document.
  { const frame = hooks.frame; hooks.frame = (now) => { for (const [id, e] of mediaByNode) if (!e.isConnected) { mediaByNode.delete(id); mediaOf(e).paused = true; mediaOf(e).opened = ''; native.mediaClose(id); } return frame(now); }; }
  // Media already in the page when it loads starts as it would have had it been put there.
  if (!WORKER && mediaPlayable) addTimer(() => { for (const e of document.querySelectorAll('video, audio')) activate(e); }, 0, false, []);
  // ---- The browser's own functions ----
  // Built into the browser, its functions say they are native, as every browser's do, rather
  // than showing how this one happens to write them. Only what is here before pages run is.
  {
    const natives = new WeakSet(), seen = new WeakSet();
    const visit = (object, depth) => {
      if (object === null || (typeof object !== 'object' && typeof object !== 'function') || seen.has(object) || depth > 5) return;
      seen.add(object);
      for (const key of Reflect.ownKeys(object)) {
        let found; try { found = Object.getOwnPropertyDescriptor(object, key); } catch (_) { continue; }
        if (!found) continue;
        for (const value of [found.value, found.get, found.set]) {
          if (typeof value === 'function') { natives.add(value); visit(value, depth + 1); if (value.prototype) visit(value.prototype, depth + 1); }
          else if (value && typeof value === 'object') visit(value, depth + 1);
        }
      }
      visit(Object.getPrototypeOf(object), depth + 1);
    };
    visit(global, 0);
    const source = Function.prototype.toString;
    const toString = { toString() { return natives.has(this) ? `function ${String(this.name ?? '').replace(/^bound /, '')}() { [native code] }` : Reflect.apply(source, this, []); } }.toString;
    natives.add(toString);
    Object.defineProperty(Function.prototype, 'toString', { value: toString, writable: true, configurable: true, enumerable: false });
  }
  return hooks;
})
