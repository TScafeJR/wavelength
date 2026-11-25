// GLSL ES 1.00 and 3.00, turned into JavaScript the engine can optimise.
// Vectors and matrices become single numbers, so that shaders make no objects as they run.
(function () {
  'use strict';

  // ---- Types ----
  const T = Object.create(null);
  const scalar = (name, code) => { T[name] = { k: 'scalar', name, base: code, n: 1 }; };
  scalar('float', 'f'); scalar('int', 'i'); scalar('uint', 'u'); scalar('bool', 'b'); T.void = { k: 'void', name: 'void', n: 0 };
  for (const [prefix, base] of [['vec', 'f'], ['ivec', 'i'], ['uvec', 'u'], ['bvec', 'b']]) for (let n = 2; n <= 4; n++) T[prefix + n] = { k: 'vec', name: prefix + n, base, n };
  for (let c = 2; c <= 4; c++) for (let r = 2; r <= 4; r++) T[`mat${c}x${r}`] = { k: 'mat', name: c === r ? 'mat' + c : `mat${c}x${r}`, base: 'f', n: c * r, c, r };
  for (let c = 2; c <= 4; c++) T['mat' + c] = T[`mat${c}x${c}`];
  for (const prefix of ['', 'i', 'u']) for (const shape of ['2D', 'Cube', '3D', '2DArray']) T[prefix + 'sampler' + shape] = { k: 'sampler', name: prefix + 'sampler' + shape, base: 's', n: 1, shape, out: prefix || 'f' };
  for (const shape of ['2D', 'Cube', '2DArray']) T[`sampler${shape}Shadow`] = { k: 'sampler', name: `sampler${shape}Shadow`, base: 's', n: 1, shape, out: 'f', shadow: true };
  const SCALARS = { f: T.float, i: T.int, u: T.uint, b: T.bool };
  const vecOf = (base, n) => n === 1 ? SCALARS[base] : T[{ f: 'vec', i: 'ivec', u: 'uvec', b: 'bvec' }[base] + n];
  const arrayOf = (of, len) => ({ k: 'array', of, len, n: of.n * len, name: `${of.name}[${len}]` });
  const same = (a, b) => a === b || a.k === 'array' && b.k === 'array' && a.len === b.len && same(a.of, b.of) || a.k === 'struct' && b.k === 'struct' && (a.name === b.name || a.name.startsWith('anonymous') && b.name.startsWith('anonymous')) && a.fields.length === b.fields.length && a.fields.every((f, i) => f.name === b.fields[i].name && same(f.type, b.fields[i].type));
  const hasArray = (t) => t.k === 'array' || t.k === 'struct' && t.fields.some((f) => hasArray(f.type));
  const baseAt = (t, i) => { while (t.k === 'array') { i %= t.of.n; t = t.of; } if (t.k !== 'struct') return t.base; for (const f of t.fields) { if (i < f.type.n) return baseAt(f.type, i); i -= f.type.n; } return 'f'; };
  const baseAtAny = (t, base) => t.k === 'array' ? baseAtAny(t.of, base) : t.k === 'struct' ? t.fields.some((f) => baseAtAny(f.type, base)) : t.base === base;
  const fieldOf = (t, name) => { let off = 0; for (const f of t.fields) { if (f.name === name) return { type: f.type, off }; off += f.type.n; } return null; };

  class Fault extends Error { constructor(line, text) { super(text); this.line = line; } }

  // ---- Preprocessor ----
  const TOKEN = /\s+|(0[xX][0-9a-fA-F]+[uU]?|(?:\d+\.\d*|\.\d+)(?:[eE][+-]?\d+)?[fF]?|\d+[eE][+-]?\d+[fF]?|\d+[uU]?)|([A-Za-z_]\w*)|(<<=|>>=|\+\+|--|<<|>>|<=|>=|==|!=|&&|\|\||\^\^|\+=|-=|\*=|\/=|%=|&=|\|=|\^=|[-+*\/%<>=!&|^~?:;,.(){}\[\]])|(.)/gs;
  const tokenize = (text, line) => {
    const out = []; TOKEN.lastIndex = 0;
    for (let m; (m = TOKEN.exec(text));) { if (m[1] !== undefined) out.push({ t: 'num', v: m[1], line }); else if (m[2] !== undefined) out.push({ t: 'id', v: m[2], line }); else if (m[3] !== undefined) out.push({ t: 'op', v: m[3], line }); else if (m[4] !== undefined) out.push({ t: 'bad', v: m[4], line }); }
    return out;
  };
  const EXTENSIONS = new Set(['GL_OES_standard_derivatives', 'GL_EXT_shader_texture_lod', 'GL_EXT_frag_depth', 'GL_EXT_draw_buffers', 'GL_OES_EGL_image_external', 'GL_EXT_shader_non_constant_global_initializers']);
  function preprocess(source, stage, enabled) {
    let version = 100; const text = String(source).replace(/\\\r?\n/g, ' ').replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (c) => c.startsWith('//') ? ' ' : c.replace(/[^\n]/g, ' ') || ' ');
    const macros = new Map(), out = [], stack = []; let pending = [];
    const set = (name, value) => macros.set(name, { params: null, body: tokenize(String(value), 0) });
    const found = /^\s*#\s*version\s+(\d+)(\s+es)?/.exec(text); if (found) { version = +found[1]; if (version !== 100 && !(version === 300 && found[2])) throw new Fault(1, `version '${found[1]}' is not supported`); if (version === 300 && !enabled.webgl2) throw new Fault(1, "version '300 es' is not supported"); }
    set('__VERSION__', version); set('GL_ES', 1); set('GL_FRAGMENT_PRECISION_HIGH', 1);
    if (version === 100) for (const name of EXTENSIONS) if (enabled[name]) set(name, 1);
    const expand = (tokens, hidden) => {
      const result = [];
      for (let i = 0; i < tokens.length; i++) {
        const token = tokens[i], macro = token.t === 'id' && !hidden.has(token.v) ? macros.get(token.v) : null;
        if (token.t === 'id' && token.v === '__LINE__') { result.push({ t: 'num', v: String(token.line), line: token.line }); continue; }
        if (!macro) { result.push(token); continue; }
        const inner = new Set(hidden).add(token.v);
        if (!macro.params) { result.push(...expand(macro.body.map((b) => ({ ...b, line: token.line })), inner)); continue; }
        if (!tokens[i + 1] || tokens[i + 1].v !== '(') { result.push(token); continue; }
        const args = [[]]; let depth = 0, j = i + 1;
        for (; j < tokens.length; j++) { const v = tokens[j].v; if (v === '(' && depth++ === 0) continue; if (v === ')' && --depth === 0) break; if (v === ',' && depth === 1) args.push([]); else args[args.length - 1].push(tokens[j]); }
        if (j >= tokens.length) throw new Fault(token.line, `'${token.v}' : unterminated macro`);
        const given = args.map((a) => expand(a, hidden)); const body = [];
        for (const b of macro.body) { const at = b.t === 'id' ? macro.params.indexOf(b.v) : -1; if (at >= 0) body.push(...(given[at] || [])); else body.push({ ...b, line: token.line }); }
        result.push(...expand(body, inner)); i = j;
        if (result.length > 500000) throw new Fault(token.line, 'macros are too long');
      }
      return result;
    };
    const flush = () => { if (pending.length) { for (const token of expand(pending, new Set())) out.push(token); pending = []; } };
    const evaluate = (tokens, line) => {
      const list = []; for (let i = 0; i < tokens.length; i++) { const token = tokens[i]; if (token.v === 'defined') { const paren = tokens[i + 1] && tokens[i + 1].v === '('; const name = tokens[i + (paren ? 2 : 1)]; list.push({ t: 'num', v: name && macros.has(name.v) ? '1' : '0', line }); i += paren ? 3 : 1; } else list.push(token); }
      const all = expand(list, new Set()); let at = 0;
      const LEVELS = [['||'], ['&&'], ['|'], ['^'], ['&'], ['==', '!='], ['<', '>', '<=', '>='], ['<<', '>>'], ['+', '-'], ['*', '/', '%']];
      const act = { '||': (a, b) => +(a || b), '&&': (a, b) => +(a && b), '|': (a, b) => a | b, '^': (a, b) => a ^ b, '&': (a, b) => a & b, '==': (a, b) => +(a === b), '!=': (a, b) => +(a !== b), '<': (a, b) => +(a < b), '>': (a, b) => +(a > b), '<=': (a, b) => +(a <= b), '>=': (a, b) => +(a >= b), '<<': (a, b) => a << b, '>>': (a, b) => a >> b, '+': (a, b) => a + b, '-': (a, b) => a - b, '*': (a, b) => a * b, '/': (a, b) => (b ? Math.trunc(a / b) : 0), '%': (a, b) => (b ? a % b : 0) };
      const primary = () => { const token = all[at++]; if (!token) throw new Fault(line, 'unexpected end of condition'); if (token.v === '(') { const v = level(0); at++; return v; } if (token.v === '!') return +!primary(); if (token.v === '-') return -primary(); if (token.v === '+') return primary(); if (token.v === '~') return ~primary(); if (token.t === 'num') return parseInt(token.v) | 0; return 0; };
      const level = (n) => { if (n === LEVELS.length) return primary(); let v = level(n + 1); while (all[at] && LEVELS[n].includes(all[at].v)) { const op = all[at++].v; v = act[op](v, level(n + 1)); } return v; };
      return level(0);
    };
    const active = () => stack.every((s) => s.on);
    text.split('\n').forEach((raw, index) => {
      const line = index + 1, directive = /^\s*#\s*(\w*)(.*)$/s.exec(raw);
      if (!directive) { if (active()) for (const token of tokenize(raw, line)) pending.push(token); return; }
      const [, name, rest] = directive;
      if (name === 'if' || name === 'ifdef' || name === 'ifndef') { flush(); let on = false; if (active()) on = name === 'if' ? !!evaluate(tokenize(rest, line), line) : macros.has(rest.trim().split(/\W/)[0]) === (name === 'ifdef'); stack.push({ on, done: on, outer: active() }); return; }
      const top = stack[stack.length - 1];
      if (name === 'elif' || name === 'else' || name === 'endif') {
        flush(); if (!top) throw new Fault(line, `unexpected #${name}`);
        if (name === 'endif') { stack.pop(); return; }
        if (top.done) top.on = false; else { top.on = top.outer && (name === 'else' || !!evaluate(tokenize(rest, line), line)); top.done = top.on; } return;
      }
      if (!active()) return; flush();
      if (name === 'define') { const m = /^\s*(\w+)(\(([^)]*)\))?(.*)$/s.exec(rest); if (!m) throw new Fault(line, 'bad #define'); const params = m[2] ? m[3].split(',').map((p) => p.trim()).filter(Boolean) : null; macros.set(m[1], { params, body: tokenize(m[4], line) }); }
      else if (name === 'undef') macros.delete(rest.trim());
      else if (name === 'error') throw new Fault(line, `#error ${rest.trim()}`);
      else if (name === 'extension') { const m = /^\s*(\w+)\s*:\s*(\w+)/.exec(rest); if (m && m[2] === 'require' && m[1] !== 'all' && !(version === 100 && enabled[m[1]])) throw new Fault(line, `extension '${m[1]}' is not supported`); }
      else if (!['version', 'pragma', 'line', ''].includes(name)) throw new Fault(line, `unknown directive #${name}`);
    });
    flush(); if (stack.length) throw new Fault(text.split('\n').length, 'unterminated #if');
    return { tokens: out, version };
  }

  // ---- Parser ----
  const QUALIFIERS = new Set('const attribute varying uniform in out inout flat smooth centroid invariant highp mediump lowp layout precise'.split(' '));
  const BINARY = [['||'], ['^^'], ['&&'], ['|'], ['^'], ['&'], ['==', '!='], ['<', '>', '<=', '>='], ['<<', '>>'], ['+', '-'], ['*', '/', '%']];
  const ASSIGN = new Set(['=', '+=', '-=', '*=', '/=', '%=', '<<=', '>>=', '&=', '^=', '|=']);
  class Parser {
    constructor(tokens) { this.tokens = tokens; this.at = 0; this.structs = [new Map()]; this.constants = [new Map()]; }
    get peek() { return this.tokens[this.at] || { t: 'end', v: '', line: this.tokens.length ? this.tokens[this.tokens.length - 1].line : 1 }; }
    next() { const token = this.peek; this.at++; return token; }
    is(v) { return this.peek.v === v && this.peek.t !== 'end'; }
    eat(v) { if (this.is(v)) { this.at++; return true; } return false; }
    expect(v) { const token = this.next(); if (token.v !== v) throw new Fault(token.line, `'${token.v}' : syntax error, expected '${v}'`); return token; }
    fail(text, token = this.peek) { throw new Fault(token.line, `'${token.v}' : ${text}`); }
    name() { const token = this.next(); if (token.t !== 'id') throw new Fault(token.line, `'${token.v}' : syntax error`); return token.v; }
    structNamed(name) { for (let i = this.structs.length - 1; i >= 0; i--) if (this.structs[i].has(name)) return this.structs[i].get(name); return null; }
    isType(token = this.peek) { return token.t === 'id' && (token.v in T || token.v === 'struct' || !!this.structNamed(token.v)); }
    qualifiers() {
      const q = { storage: '', flat: false, layout: {} };
      while (this.peek.t === 'id' && QUALIFIERS.has(this.peek.v)) {
        const v = this.next().v;
        if (v === 'layout') { this.expect('('); do { const key = this.name(); q.layout[key] = this.eat('=') ? this.constant(this.conditional()) : true; } while (this.eat(',')); this.expect(')'); }
        else if (v === 'flat') q.flat = true; else if (v === 'invariant') q.invariant = true; else if (['smooth', 'centroid', 'highp', 'mediump', 'lowp', 'precise'].includes(v)) { /* nothing depends on these */ } else q.storage = q.storage === 'const' && v === 'in' ? 'const in' : v;
      }
      return q;
    }
    type() {
      const token = this.next(); let type;
      if (token.v === 'struct') type = this.struct(); else type = this.structNamed(token.v) || (token.v in T ? T[token.v] : null);
      if (!type) throw new Fault(token.line, `'${token.v}' : undeclared type`);
      return this.arrays(type, true);
    }
    arrays(type, leading) { const sizes = []; while (this.is('[')) { this.next(); sizes.push(this.is(']') ? -1 : this.constant(this.conditional())); this.expect(']'); } for (const size of sizes.reverse()) { if (size === 0 || size < -1 || size > 65536) this.fail('array size'); type = arrayOf(type, size); } return type; }
    struct() {
      const name = this.peek.t === 'id' ? this.name() : `anonymous${this.at}`, fields = []; this.expect('{');
      while (!this.eat('}')) { this.qualifiers(); const base = this.type(); do { const field = this.name(); fields.push({ name: field, type: this.arrays(base) }); } while (this.eat(',')); this.expect(';'); }
      const type = { k: 'struct', name, fields, n: fields.reduce((n, f) => n + f.type.n, 0) }; this.structs[this.structs.length - 1].set(name, type); return type;
    }
    constant(e) { const v = this.fold(e); if (v === null) throw new Fault(e.line, 'a constant is needed'); return v; }
    fold(e) {
      switch (e.k) {
        case 'num': return e.value; case 'bool': return +e.value;
        case 'id': for (let i = this.constants.length - 1; i >= 0; i--) if (this.constants[i].has(e.name)) return this.constants[i].get(e.name); return { gl_MaxDrawBuffers: 8, gl_MaxVertexAttribs: 16, gl_MaxTextureImageUnits: 16, gl_MaxVaryingVectors: 16, gl_MaxVertexUniformVectors: 1024, gl_MaxFragmentUniformVectors: 1024, gl_MaxCombinedTextureImageUnits: 32, gl_MaxVertexTextureImageUnits: 16 }[e.name] ?? null;
        case 'un': { const v = this.fold(e.a); return v === null ? null : e.op === '-' ? -v : e.op === '+' ? v : e.op === '!' ? +!v : ~v; }
        case 'bin': { const a = this.fold(e.a), b = this.fold(e.b); if (a === null || b === null) return null; switch (e.op) { case '+': return a + b; case '-': return a - b; case '*': return a * b; case '/': return e.a.type === 'f' ? a / b : b ? Math.trunc(a / b) : 0; case '%': return b ? a % b : 0; case '<<': return a << b; case '>>': return a >> b; case '&': return a & b; case '|': return a | b; case '^': return a ^ b; case '<': return +(a < b); case '>': return +(a > b); case '<=': return +(a <= b); case '>=': return +(a >= b); case '==': return +(a === b); case '!=': return +(a !== b); case '&&': return +(a && b); case '||': return +(a || b); default: return null; } }
        case 'cond': { const c = this.fold(e.c); return c === null ? null : this.fold(c ? e.a : e.b); }
        case 'call': if (e.type && e.args.length === 1 && e.type.k === 'scalar') { const v = this.fold(e.args[0]); return v === null ? null : e.type === T.int ? Math.trunc(v) : e.type === T.uint ? Math.trunc(v) >>> 0 : v; } return null;
        default: return null;
      }
    }
    unit() { const list = []; while (this.at < this.tokens.length) { if (this.eat(';')) continue; list.push(this.external()); } return list; }
    external() {
      const line = this.peek.line;
      if (this.eat('precision')) { this.next(); this.next(); this.expect(';'); return { k: 'none' }; }
      const q = this.qualifiers();
      if (q.invariant && this.peek.t === 'id' && !this.isType()) { do this.name(); while (this.eat(',')); this.expect(';'); return { k: 'none' }; }
      if (this.eat(';')) return { k: 'none' };
      if ((q.storage === 'uniform') && this.peek.t === 'id' && !this.isType() && this.tokens[this.at + 1] && this.tokens[this.at + 1].v === '{') return this.block(q, line);
      const type = this.type();
      if (this.eat(';')) return { k: 'none' };
      if (this.tokens[this.at + 1] && this.tokens[this.at + 1].v === '(') return this.func(type, line);
      return this.vars(q, type, line);
    }
    block(q, line) {
      const name = this.name(), members = []; this.expect('{');
      while (!this.eat('}')) { const mq = this.qualifiers(), base = this.type(); do { const member = this.name(); members.push({ name: member, type: this.arrays(base), rowMajor: !!(mq.layout.row_major || q.layout.row_major && !mq.layout.column_major) }); } while (this.eat(',')); this.expect(';'); }
      let instance = null, count = 0; if (this.peek.t === 'id') { instance = this.name(); if (this.eat('[')) { count = this.constant(this.conditional()); this.expect(']'); } } this.expect(';');
      return { k: 'block', name, members, instance, count, line };
    }
    vars(q, type, line) {
      const vars = [];
      do {
        const token = this.peek, name = this.name(); let full = this.arrays(type), init = null;
        if (this.eat('=')) init = this.assignment();
        if (full.k === 'array' && full.len < 0) { const given = init && init.type; if (!given || given.k !== 'array') this.fail('array size is missing', token); full = given; }
        if (q.storage === 'const' && init && full.k === 'scalar') { const v = this.fold(init); if (v !== null) this.constants[this.constants.length - 1].set(name, v); else this.constants[this.constants.length - 1].set(name, null); } else if (this.constants.length > 1 || this.constants[0].has(name)) this.constants[this.constants.length - 1].set(name, null);
        vars.push({ name, type: full, init, line: token.line });
      } while (this.eat(','));
      this.expect(';'); return { k: 'var', q, vars, line };
    }
    func(ret, line) {
      const name = this.name(), params = []; this.expect('(');
      if (!(this.is('void') && this.tokens[this.at + 1].v === ')' && this.next()) && !this.is(')')) do { const q = this.qualifiers(), type = this.type(); const pname = this.peek.t === 'id' ? this.name() : `unused${this.at}`; params.push({ name: pname, type: this.arrays(type), dir: q.storage.replace(/^const ?/, '') || 'in' }); } while (this.eat(','));
      this.expect(')'); if (this.eat(';')) return { k: 'proto', name, ret, params, line };
      this.push(); for (const p of params) this.constants[this.constants.length - 1].set(p.name, null); const body = this.compound(false); this.pop(); return { k: 'func', name, ret, params, body, line };
    }
    push() { this.structs.push(new Map()); this.constants.push(new Map()); } pop() { this.structs.pop(); this.constants.pop(); }
    compound(scoped = true) { const line = this.expect('{').line, list = []; if (scoped) this.push(); while (!this.eat('}')) { if (this.peek.t === 'end') this.fail('unexpected end'); list.push(this.statement()); } if (scoped) this.pop(); return { k: 'block', list, line }; }
    startsDeclaration() { const token = this.peek; if (token.t !== 'id') return false; if (token.v === 'const' || token.v === 'highp' || token.v === 'mediump' || token.v === 'lowp' || token.v === 'struct' || token.v === 'precise') return true; if (!this.isType()) return false; let i = this.at + 1; while (this.tokens[i] && this.tokens[i].v === '[') { while (this.tokens[i] && this.tokens[i].v !== ']') i++; i++; } return !!this.tokens[i] && (this.tokens[i].t === 'id' || this.tokens[i].v === ';'); }
    statement() {
      const token = this.peek, line = token.line;
      if (token.v === '{') return this.compound();
      if (this.eat(';')) return { k: 'none' };
      if (token.t === 'id') switch (token.v) {
        case 'precision': this.next(); this.next(); this.next(); this.expect(';'); return { k: 'none' };
        case 'if': { this.next(); this.expect('('); const c = this.expression(); this.expect(')'); const a = this.scoped(); return { k: 'if', c, a, b: this.eat('else') ? this.scoped() : null, line }; }
        case 'for': { this.next(); this.push(); this.expect('('); let init = { k: 'none' }; if (!this.eat(';')) init = this.simple(); let cond = null; if (!this.is(';')) cond = this.condition(); this.expect(';'); const step = this.is(')') ? null : this.expression(); this.expect(')'); const body = this.scoped(); this.pop(); return { k: 'for', init, cond, step, body, line }; }
        case 'while': { this.next(); this.push(); this.expect('('); const cond = this.condition(); this.expect(')'); const body = this.scoped(); this.pop(); return { k: 'for', init: { k: 'none' }, cond, step: null, body, line }; }
        case 'do': { this.next(); const body = this.scoped(); this.expect('while'); this.expect('('); const cond = this.expression(); this.expect(')'); this.expect(';'); return { k: 'do', body, cond, line }; }
        case 'switch': { this.next(); this.expect('('); const value = this.expression(); this.expect(')'); this.expect('{'); this.push(); const cases = []; while (!this.eat('}')) { if (this.eat('case')) { cases.push({ value: this.expression(), list: [] }); this.expect(':'); } else if (this.eat('default')) { this.expect(':'); cases.push({ value: null, list: [] }); } else { if (!cases.length) this.fail('syntax error'); cases[cases.length - 1].list.push(this.statement()); } } this.pop(); return { k: 'switch', value, cases, line }; }
        case 'return': { this.next(); const value = this.is(';') ? null : this.expression(); this.expect(';'); return { k: 'return', value, line }; }
        case 'break': case 'continue': case 'discard': this.next(); this.expect(';'); return { k: token.v, line };
      }
      return this.simple();
    }
    scoped() { this.push(); const s = this.statement(); this.pop(); return s; }
    simple() { const line = this.peek.line; if (this.startsDeclaration()) { const q = this.qualifiers(), type = this.type(); if (this.eat(';')) return { k: 'none' }; return this.vars(q, type, line); } const e = this.expression(); this.expect(';'); return { k: 'expr', e, line }; }
    condition() { if (this.startsDeclaration()) { this.qualifiers(); const type = this.type(), line = this.peek.line, name = this.name(); this.expect('='); const init = this.assignment(); return { k: 'declared', name, type, init, line }; } return this.expression(); }
    expression() { let e = this.assignment(); while (this.is(',')) { const line = this.next().line; e = { k: 'comma', a: e, b: this.assignment(), line }; } return e; }
    assignment() { const a = this.conditional(); if (this.peek.t === 'op' && ASSIGN.has(this.peek.v)) { const token = this.next(); return { k: 'assign', op: token.v, a, b: this.assignment(), line: token.line }; } return a; }
    conditional() { const c = this.binary(0); if (!this.is('?')) return c; const line = this.next().line, a = this.assignment(); this.expect(':'); return { k: 'cond', c, a, b: this.assignment(), line }; }
    binary(level) { if (level === BINARY.length) return this.unary(); let a = this.binary(level + 1); while (this.peek.t === 'op' && BINARY[level].includes(this.peek.v)) { const token = this.next(); a = { k: 'bin', op: token.v, a, b: this.binary(level + 1), line: token.line }; } return a; }
    unary() { const token = this.peek; if (token.t === 'op' && ['+', '-', '!', '~', '++', '--'].includes(token.v)) { this.next(); const a = this.unary(); return { k: token.v.length === 2 ? 'pre' : 'un', op: token.v, a, line: token.line }; } return this.postfix(); }
    postfix() {
      let e = this.primary();
      for (;;) {
        const token = this.peek;
        if (this.eat('[')) { const index = this.expression(); this.expect(']'); e = { k: 'index', a: e, index, line: token.line }; }
        else if (this.eat('.')) { const field = this.name(); if (field === 'length' && this.eat('(')) { this.expect(')'); e = { k: 'length', a: e, line: token.line }; } else e = { k: 'field', a: e, field, line: token.line }; }
        else if (this.is('++') || this.is('--')) e = { k: 'post', op: this.next().v, a: e, line: token.line };
        else return e;
      }
    }
    args() { const list = []; if (this.is('void') && this.tokens[this.at + 1].v === ')') this.next(); if (!this.is(')')) do list.push(this.assignment()); while (this.eat(',')); this.expect(')'); return list; }
    primary() {
      const token = this.next(), line = token.line;
      if (token.t === 'num') {
        const v = token.v; if (/^0[xX]/.test(v)) { const u = /[uU]$/.test(v), n = parseInt(v, 16); return { k: 'num', type: u ? 'u' : 'i', value: u ? n >>> 0 : n | 0, line }; }
        if (/[.eE]|[fF]$/.test(v)) return { k: 'num', type: 'f', value: Math.abs(parseFloat(v)) > 3.4028235677973366e38 ? Infinity : parseFloat(v), line };
        const u = /[uU]$/.test(v), n = /^0\d/.test(v) ? parseInt(v, 8) : parseInt(v, 10); return { k: 'num', type: u ? 'u' : 'i', value: u ? n >>> 0 : n | 0, line };
      }
      if (token.v === '(') { const e = this.expression(); this.expect(')'); return e; }
      if (token.t === 'id') {
        if (token.v === 'true' || token.v === 'false') return { k: 'bool', value: token.v === 'true', line };
        const struct = this.structNamed(token.v), shadowed = this.constants.some((c, i) => i > 0 && c.has(token.v));
        if (!shadowed && (struct || token.v in T)) {
          let type = struct || T[token.v]; type = this.arrays(type); this.expect('('); const args = this.args();
          if (type.k === 'array' && type.len < 0) type = arrayOf(type.of, args.length);
          return { k: 'call', name: token.v, type, args, line };
        }
        if (this.eat('(')) return { k: 'call', name: token.v, type: null, args: this.args(), line };
        return { k: 'id', name: token.v, line };
      }
      throw new Fault(line, `'${token.v}' : syntax error`);
    }
  }

  // ---- Code ----
  const ATOM = /^(?:[A-Za-z_$][\w$]*|\d+(?:\.\d+)?(?:e[+-]?\d+)?|[A-Za-z_$][\w$]*\[\d+\])$/;
  const CONSTANT = /^(?:\d+(?:\.\d+)?(?:e[+-]?\d+)?|t\d+|true|false)$/;
  const literal = (v) => Number.isFinite(v) ? v < 0 || Object.is(v, -0) ? `(${v})` : String(v) : v > 0 ? 'Infinity' : v < 0 ? '(-Infinity)' : 'NaN';
  const effects = (e) => !!e && typeof e === 'object' && (e.k === 'assign' || e.k === 'pre' || e.k === 'post' || e.k === 'call' && !e.type && !(e.name in BUILTINS) || (e.k === 'call' ? e.args.some(effects) : effects(e.a) || effects(e.b) || effects(e.c) || effects(e.index)));
  // Where things are kept in each stage's memory.
  const LAYOUT = { vertex: { gl_Position: ['vec4', 0], gl_PointSize: ['float', 4], gl_VertexID: ['int', 5], gl_InstanceID: ['int', 6] }, fragment: { gl_FragCoord: ['vec4', 0], gl_FrontFacing: ['bool', 4], gl_PointCoord: ['vec2', 5], gl_FragDepth: ['float', 7], gl_FragDepthEXT: ['float', 7] }, OUT: 8, DISCARD: 40, USER: 48 };
  const DEPTH_RANGE = { k: 'struct', name: 'gl_DepthRangeParameters', n: 3, fields: ['near', 'far', 'diff'].map((name) => ({ name, type: T.float })) };
  const CONSTANTS = { gl_MaxVertexAttribs: 16, gl_MaxVertexUniformVectors: 1024, gl_MaxVaryingVectors: 16, gl_MaxVertexTextureImageUnits: 16, gl_MaxCombinedTextureImageUnits: 32, gl_MaxTextureImageUnits: 16, gl_MaxFragmentUniformVectors: 1024, gl_MaxDrawBuffers: 8, gl_MaxVertexOutputVectors: 16, gl_MaxFragmentInputVectors: 16, gl_MinProgramTexelOffset: -8, gl_MaxProgramTexelOffset: 7 };
  const LIMITS100 = { gl_MaxDrawBuffers: 1 };

  class Gen {
    // `uniforms` gives each uniform its place; it is filled in as they are met when compiling alone.
    constructor(stage, unit, version, uniforms) {
      Object.assign(this, { stage, unit, version, uniforms, lines: [], temps: 0, scopes: [new Map()], memory: [], g: LAYOUT.USER, functions: new Map(), loops: [], used: new Set(), inputs: [], outputs: [], blocks: [], derivatives: false, depthWritten: false, discards: false, varyingsWritten: new Set() });
    }
    emit(line) { this.lines.push(line); }
    temp(expr) { const name = 't' + this.temps++; this.emit(`const ${name}=${expr};`); return name; }
    fail(node, text) { throw new Fault(node.line || 1, text); }
    capture(f) { const outer = this.lines; this.lines = []; try { const value = f(); return [value, this.lines]; } finally { this.lines = outer; } }
    lookup(name) { for (let i = this.scopes.length - 1; i >= 0; i--) { const s = this.scopes[i].get(name); if (s) return s; } return null; }
    declare(node, name, sym) { const scope = this.scopes[this.scopes.length - 1]; if (scope.has(name) && this.scopes.length > 1) this.fail(node, `'${name}' : redefinition`); scope.set(name, sym); return sym; }
    allocate(n) { const at = this.g; this.g += n; return at; }
    mem(arr, off, dyn = null) { return { mem: { arr, off, dyn }, at: (i) => dyn === null ? `${arr}[${off + i}]` : `${arr}[${dyn}+${off + i}]` }; }
    named(names) { return { at: (i) => names[i], names }; }
    loadSlot(place, i, base) { if (base === 's') return place.at(i).replace(/^U\[/, 'S['); const s = place.at(i); return base === 'b' && place.mem ? `(${s}!==0)` : s; }
    load(x) { if (x.v) return x.v; const v = []; for (let i = 0; i < x.t.n; i++) v.push(this.loadSlot(x.place, i, baseAt(x.t, i))); return x.v = v; }
    // Values that can be named any number of times.
    atoms(x) { const v = this.load(x); for (let i = 0; i < v.length; i++) if (!ATOM.test(v[i])) v[i] = this.temp(v[i]); return v; }
    frozen(x) { if (x.t.k === 'array' || hasArray(x.t)) return x; const v = this.load(x).slice(); for (let i = 0; i < v.length; i++) if (!CONSTANT.test(v[i])) v[i] = this.temp(v[i]); return { t: x.t, v }; }
    storeSlot(place, i, base, expr) { this.emit(`${place.at(i)}=${base === 'b' && place.mem ? `+(${expr})` : expr};`); }
    store(node, place, type, x) {
      if (!same(type, x.t)) this.fail(node, `'=' : cannot convert from '${x.t.name}' to '${type.name}'`);
      if (hasArray(type) && x.place && x.place.mem && place.mem && !baseAtAny(type, 's')) { const a = place.mem, b = x.place.mem; this.emit(`for(let i=0;i<${type.n};i++)${a.arr}[${a.dyn === null ? '' : a.dyn + '+'}${a.off}+i]=${b.arr}[${b.dyn === null ? '' : b.dyn + '+'}${b.off}+i];`); return; }
      let v = this.load(x); if (v.length > 1) v = v.map((e) => CONSTANT.test(e) ? e : this.temp(e));
      v.forEach((e, i) => this.storeSlot(place, i, baseAt(type, i), e));
    }
    memory_(n, type) { const name = 'm' + this.memory.length; this.memory.push(type && baseAtAny(type, 's') ? `const ${name}=new Array(${n}).fill(0);` : `const ${name}=new Float64Array(${n});`); return name; }
    variable(node, name, type, x) {
      if (type.k === 'void') this.fail(node, `'${name}' : cannot be void`);
      if (type.k === 'sampler') this.fail(node, `'${name}' : samplers must be uniforms`);
      if (hasArray(type) || type.k === 'mat') { const place = this.mem(this.memory_(type.n), 0); if (x) this.store(node, place, type, x); else this.emit(`${place.mem.arr}.fill(0);`); return { type, place }; }
      const id = `v${this.temps++}`, names = []; for (let i = 0; i < type.n; i++) names.push(`${id}_${i}`);
      if (x && !same(type, x.t)) this.fail(node, `'=' : cannot convert from '${x.t.name}' to '${type.name}'`);
      const v = x ? this.load(x) : null; names.forEach((n, i) => this.emit(`let ${n}=${v ? v[i] : baseAt(type, i) === 'b' ? 'false' : '0'};`));
      return { type, place: this.named(names) };
    }

    // ---- Whole shaders ----
    run() {
      const layout = LAYOUT[this.stage], top = this.scopes[0];
      for (const name of Object.keys(layout)) { if (this.version === 100 ? name === 'gl_VertexID' || name === 'gl_InstanceID' || name === 'gl_FragDepth' : name === 'gl_FragDepthEXT') continue; top.set(name, { type: T[layout[name][0]], place: this.mem('G', layout[name][1]), builtin: name, readonly: this.stage === 'fragment' ? !name.startsWith('gl_FragDepth') : name.endsWith('ID') }); }
      for (const name of Object.keys(CONSTANTS)) top.set(name, { type: T.int, value: { t: T.int, v: [literal(this.version === 100 && !this.enabled?.GL_EXT_draw_buffers && LIMITS100[name] || CONSTANTS[name])] }, readonly: true });
      top.set('gl_DepthRange', { type: DEPTH_RANGE, place: this.mem('DR', 0), readonly: true });
      if (this.stage === 'fragment' && this.version === 100) { top.set('gl_FragColor', { type: T.vec4, place: this.mem('G', LAYOUT.OUT), builtin: 'gl_FragColor' }); top.set('gl_FragData', { type: arrayOf(T.vec4, 8), place: this.mem('G', LAYOUT.OUT), builtin: 'gl_FragData' }); }
      const initial = [], bodies = [], funcs = []; let main = null; this.scopes.push(new Map());
      for (const d of this.unit) {
        if (d.k === 'var') this.global(d, initial, bodies);
        else if (d.k === 'block') this.block(d);
        else if (d.k === 'func' || d.k === 'proto') { const f = this.prototype(d); if (d.k === 'func') { if (f.body) this.fail(d, `'${d.name}' : function already has a body`); f.body = d; funcs.push(f); if (d.name === 'main') main = f; const [, code] = this.capture(() => this.func(f)); bodies.push(...code); } }
      }
      if (!main) throw new Fault(1, "'main' : function is missing");
      this.checkRecursion(funcs);
      const code = [...this.memory, ...bodies, 'return function(){', ...initial, `${main.js}();`, '};'].join('\n');
      return code;
    }
    checkRecursion(funcs) { const state = new Map(); const visit = (f) => { if (state.get(f) === 1) throw new Fault(f.body.line, `'${f.name}' : recursion`); if (state.get(f) === 2) return; state.set(f, 1); for (const c of f.calls) { if (!c.body) throw new Fault(f.body.line, `'${c.name}' : function has no body`); visit(c); } state.set(f, 2); }; funcs.forEach(visit); }
    uniform(node, name, type) {
      let u = this.uniforms.get(name);
      if (!u) { u = { name, type, slot: this.uniforms.size_ || 0 }; this.uniforms.size_ = u.slot + type.n; this.uniforms.set(name, u); }
      else if (u.type.name !== type.name) this.fail(node, `'${name}' : types differ between shaders`);
      return u;
    }
    global(d, initial, bodies) {
      for (const v of d.vars) {
        const storage = d.q.storage;
        if (storage === 'uniform') { const u = this.uniform(v, v.name, v.type); this.declare(v, v.name, { type: v.type, place: this.mem('U', u.slot), readonly: true, uniform: v.name }); continue; }
        const input = storage === 'attribute' || storage === 'in' || storage === 'varying' && this.stage === 'fragment', output = storage === 'out' || storage === 'varying' && this.stage === 'vertex';
        if (input || output) {
          const item = { name: v.name, type: v.type, flat: d.q.flat || v.type.base === 'i' || v.type.base === 'u', location: d.q.layout.location ?? -1, at: -1 };
          if (this.stage === 'fragment' && output) { item.at = LAYOUT.OUT + Math.max(item.location, 0) * 4; if (item.at + v.type.n > LAYOUT.DISCARD) this.fail(v, `'${v.name}' : location is too large`); } else item.at = this.allocate(v.type.n);
          (input ? this.inputs : this.outputs).push(item); this.declare(v, v.name, { type: v.type, place: this.mem('G', item.at), readonly: input, item }); continue;
        }
        if (storage === 'const') {
          const [sym, code] = this.capture(() => { const x = this.expr(v.init); if (hasArray(v.type)) return { ...this.variable(v, v.name, v.type, x), readonly: true }; if (!same(v.type, x.t)) this.fail(v, `'=' : cannot convert from '${x.t.name}' to '${v.type.name}'`); return { type: v.type, value: this.frozen(x), readonly: true }; });
          bodies.push(...code); this.declare(v, v.name, sym); continue;
        }
        const sym = this.declare(v, v.name, { type: v.type, place: this.mem('G', this.allocate(v.type.n)) });
        if (v.init) { const [, code] = this.capture(() => this.store(v, sym.place, v.type, this.expr(v.init))); initial.push(...code); } else initial.push(`G.fill(0,${sym.place.mem.off},${sym.place.mem.off + v.type.n});`);
      }
    }
    block(d) {
      const fields = d.members, type = { k: 'struct', name: d.name, fields, n: fields.reduce((n, f) => n + f.type.n, 0) };
      const whole = d.count ? arrayOf(type, d.count) : type, u = this.uniform(d, `${d.name}{}`, whole); u.block = d; this.blocks.push(u);
      if (d.instance) this.declare(d, d.instance, { type: whole, place: this.mem('U', u.slot), readonly: true, uniform: `${d.name}{}` });
      else { let off = 0; for (const f of fields) { this.declare(d, f.name, { type: f.type, place: this.mem('U', u.slot + off), readonly: true, uniform: `${d.name}{}` }); off += f.type.n; } }
    }
    prototype(d) {
      const key = `${d.name}(${d.params.map((p) => p.type.name).join(',')})`; let f = this.functions.get(key);
      if (!f) { f = { name: d.name, ret: d.ret, params: d.params, js: `f${this.functions.size}_${d.name}`, calls: new Set(), body: null, out: -1 }; let n = d.ret.n > 1 ? d.ret.n : 0; f.slots = d.params.map((p) => { const at = n; if (p.dir !== 'in') n += p.type.n; return at; }); if (n) f.out = this.allocate(n); f.mems = d.params.map((p) => hasArray(p.type) ? this.memory_(p.type.n, p.type) : null); this.functions.set(key, f); if (!this.byName) this.byName = new Map(); if (!this.byName.has(d.name)) this.byName.set(d.name, []); this.byName.get(d.name).push(f); }
      else if (!same(f.ret, d.ret)) this.fail(d, `'${d.name}' : return types differ`);
      return f;
    }
    func(f) {
      const d = f.body; this.current = f; this.scopes.push(new Map()); const args = [];
      const inner = this.capture(() => {
        f.locals = d.params.map((p, i) => {
          if (f.mems[i]) return this.declare(d, p.name, { type: p.type, place: this.mem(f.mems[i], 0) });
          const names = []; for (let s = 0; s < p.type.n; s++) names.push(`p${i}_${s}`);
          if (p.dir === 'out') names.forEach((n, s) => this.emit(`let ${n}=${baseAt(p.type, s) === 'b' ? 'false' : '0'};`)); else args.push(...names);
          return this.declare(d, p.name, { type: p.type, place: this.named(names), sampler: p.type.k === 'sampler' });
        });
        let last = -1; if (f.name === 'main') d.body.list.forEach((s, i) => { if (this.compares(s)) last = i; });
        // Once nothing more is compared with neighbours, the runs that only record are done.
        d.body.list.forEach((s, i) => { this.statement(s); if (i === last) this.emit('if(QD.recording)return;'); }); if (f.ret.k === 'void') this.leave(f);
      })[1];
      this.emit(`function ${f.js}(${args.join(',')}){`); this.lines.push(...inner); if (f.ret.n === 1) this.emit(`return ${f.ret.base === 'b' ? 'false' : '0'};`); this.emit('}'); this.scopes.pop(); this.current = null;
    }
    // Whether a part of the shader looks at neighbouring pixels.
    compares(node) {
      if (!node || typeof node !== 'object') return false; if (Array.isArray(node)) return node.some((n) => this.compares(n));
      if (node.k === 'call') { if (/^(dFd[xy]|fwidth)$/.test(node.name) || /^texture(2D|Cube)?(Proj|Offset|ProjOffset)?$/.test(node.name)) return true; const known = this.byName && this.byName.get(node.name); if (known && known.some((f) => { if (f.body && f.compares === undefined) { f.compares = false; f.compares = this.compares(f.body.body); } return f.compares; })) return true; return this.compares(node.args); }
      return ['a', 'b', 'c', 'e', 'index', 'list', 'vars', 'init', 'cond', 'step', 'body', 'value', 'cases'].some((key) => this.compares(node[key]));
    }
    leave(f) { f.params.forEach((p, i) => { if (p.dir !== 'in') { const to = this.mem('G', f.out + f.slots[i]); if (f.mems[i]) this.emit(`for(let i=0;i<${p.type.n};i++)G[${f.out + f.slots[i]}+i]=${f.mems[i]}[i];`); else for (let s = 0; s < p.type.n; s++) this.storeSlot(to, s, baseAt(p.type, s), f.locals[i].place.at(s)); } }); }

    // ---- Statements ----
    scope(f) { this.scopes.push(new Map()); this.emit('{'); f(); this.emit('}'); this.scopes.pop(); }
    statement(s) {
      switch (s.k) {
        case 'none': return;
        case 'block': return this.scope(() => s.list.forEach((x) => this.statement(x)));
        case 'var': for (const v of s.vars) { const x = v.init ? this.expr(v.init) : null; const sym = this.variable(v, v.name, v.type, x); if (s.q.storage === 'const') sym.readonly = true; this.declare(v, v.name, sym); } return;
        case 'expr': { const x = this.expr(s.e); if (x.v) for (const e of x.v) if (/[(]/.test(e) && !ATOM.test(e)) this.emit(`${e};`); return; }
        case 'if': { const c = this.bool(s.c); this.emit(`if(${c})`); this.scope(() => this.statement(s.a)); if (s.b) { this.emit('else'); this.scope(() => this.statement(s.b)); } return; }
        case 'for': return this.scope(() => {
          this.statement(s.init); const id = this.temps++; this.emit(`L${id}:for(;;){`); this.scopes.push(new Map());
          if (s.cond) { if (s.cond.k === 'declared') { const x = this.expr(s.cond.init), sym = this.variable(s.cond, s.cond.name, s.cond.type, x); this.declare(s.cond, s.cond.name, sym); this.emit(`if(!(${this.load({ t: sym.type, place: sym.place })[0]}))break;`); } else this.emit(`if(!(${this.bool(s.cond)}))break;`); }
          this.loops.push({ out: 'L' + id, again: 'C' + id }); this.emit(`C${id}:`); this.scope(() => this.statement(s.body)); this.loops.pop();
          if (s.step) this.statement({ k: 'expr', e: s.step, line: s.line }); this.scopes.pop(); this.emit('}');
        });
        case 'do': { const id = this.temps++; this.emit(`L${id}:for(;;){`); this.loops.push({ out: 'L' + id, again: 'C' + id }); this.emit(`C${id}:`); this.scope(() => this.statement(s.body)); this.loops.pop(); this.emit(`if(!(${this.bool(s.cond)}))break;`); this.emit('}'); return; }
        case 'switch': { const x = this.expr(s.value); if (x.t !== T.int && x.t !== T.uint) this.fail(s, 'switch needs an integer'); const id = this.temps++; this.emit(`W${id}:switch(${this.load(x)[0]}){`); this.scopes.push(new Map()); this.loops.push({ out: 'W' + id, again: null }); for (const c of s.cases) { if (c.value) { const [v, code] = this.capture(() => this.load(this.expr(c.value))[0]); if (code.length) this.fail(s, 'case needs a constant'); this.emit(`case ${v}:`); } else this.emit('default:'); c.list.forEach((x2) => this.statement(x2)); } this.loops.pop(); this.scopes.pop(); this.emit('}'); return; }
        case 'break': if (!this.loops.length) this.fail(s, 'break outside a loop'); this.emit(`break ${this.loops[this.loops.length - 1].out};`); return;
        case 'continue': { const loop = [...this.loops].reverse().find((l) => l.again); if (!loop) this.fail(s, 'continue outside a loop'); this.emit(`break ${loop.again};`); return; }
        case 'discard': if (this.stage !== 'fragment') this.fail(s, 'discard outside a fragment shader'); this.discards = true; this.emit(`G[${LAYOUT.DISCARD}]=1;`); if (this.current.name === 'main') this.emit('if(!QD.recording)return;'); return;
        case 'return': {
          const f = this.current; if (!s.value) { if (f.ret.k !== 'void') this.fail(s, 'a value must be returned'); this.leave(f); this.emit('return;'); return; }
          const x = this.expr(s.value); if (!same(x.t, f.ret)) this.fail(s, `'return' : cannot convert from '${x.t.name}' to '${f.ret.name}'`);
          if (f.ret.n === 1 && !hasArray(f.ret)) { const v = this.frozen(x).v[0]; this.leave(f); this.emit(`return ${v};`); } else { this.store(s, this.mem('G', f.out), f.ret, x); this.leave(f); this.emit('return;'); } return;
        }
        default: this.fail(s, 'syntax error');
      }
    }

    // ---- Expressions ----
    bool(e) { const x = this.expr(e); if (x.t !== T.bool) this.fail(e, 'a boolean is needed'); return this.load(x)[0]; }
    // Evaluates several expressions in order, keeping earlier ones from changing under later ones.
    list(es) { const out = []; es.forEach((e, i) => { let x = this.expr(e); if (es.slice(i + 1).some(effects)) x = this.frozen(x); out.push(x); }); return out; }
    expr(e) {
      switch (e.k) {
        case 'num': return { t: SCALARS[e.type], v: [literal(e.value)] };
        case 'bool': return { t: T.bool, v: [String(e.value)] };
        case 'id': return this.identifier(e);
        case 'comma': { const a = this.expr(e.a); if (a.v && effects(e.a)) for (const v of a.v) if (!ATOM.test(v)) this.temp(v); return this.expr(e.b); }
        case 'un': { const x = this.expr(e.a); if (e.op === '+') return { t: x.t, v: this.load(x) }; const v = this.load(x), b = x.t.base; if (e.op === '!') { if (x.t !== T.bool) this.fail(e, "'!' : wrong operand"); return { t: T.bool, v: [`(!${v[0]})`] }; } if (e.op === '~') return { t: x.t, v: v.map((s) => b === 'u' ? `(~${s}>>>0)` : `(~${s})`) }; if (!b || b === 'b' || b === 's') this.fail(e, "'-' : wrong operand"); return { t: x.t, v: v.map((s) => b === 'f' ? `(-${s})` : b === 'u' ? `(-${s}>>>0)` : `(-${s}|0)`) }; }
        case 'bin': return this.binary(e);
        case 'cond': return this.conditional(e);
        case 'assign': return this.assign(e);
        case 'pre': case 'post': { const x = this.lvalue(e.a), old = this.frozen({ t: x.t, place: x.place }), one = { t: SCALARS[x.t.base], v: ['1'] }, result = this.frozen(this.arith(e, e.op[0], old, one)); this.store(e, x.place, x.t, result); return e.k === 'pre' ? result : old; }
        case 'field': return this.field(this.expr(e.a), e);
        case 'index': return this.index(this.expr(e.a), e);
        case 'length': { const t = this.expr(e.a).t; if (t.k !== 'array') this.fail(e, 'length of something that is no array'); return { t: T.int, v: [String(t.len)] }; }
        case 'call': return this.call(e);
        default: this.fail(e, 'syntax error');
      }
    }
    identifier(e) {
      const s = this.lookup(e.name); if (!s) this.fail(e, `'${e.name}' : undeclared identifier`);
      if (s.uniform) this.used.add(s.uniform); if (s.item) this.used.add(s.item.name); if (s.builtin) this.used.add(s.builtin);
      if (s.value) return { t: s.type, v: s.value.v.slice(), readonly: true };
      return { t: s.type, place: s.place, readonly: s.readonly, sym: s };
    }
    lvalue(e) { const x = this.expr(e); if (!x.place || x.readonly) this.fail(e, 'l-value required'); if (x.sym && /^gl_FragDepth/.test(x.sym.builtin || '')) this.depthWritten = true; return x; }
    field(x, e) {
      const t = x.t;
      if (t.k === 'struct') { const f = fieldOf(t, e.field); if (!f) this.fail(e, `'${e.field}' : no such field`); return this.part(x, f.type, f.off); }
      if (t.k !== 'vec' && !(t.k === 'scalar' && false)) this.fail(e, `'${e.field}' : field selection needs a vector or a structure`);
      const set = ['xyzw', 'rgba', 'stpq'].find((s) => [...e.field].every((c) => s.includes(c))); const idx = set && e.field.length <= 4 ? [...e.field].map((c) => set.indexOf(c)) : null;
      if (!idx || idx.some((i) => i >= t.n)) this.fail(e, `'${e.field}' : illegal vector field selection`);
      const type = vecOf(t.base, idx.length); if (x.place && !x.v) { const p = x.place, distinct = new Set(idx).size === idx.length; if (p.pick) { const all = this.load({ t, place: p }); return { t: type, v: idx.map((i) => all[i]), readonly: true }; } return { t: type, place: { at: (i) => p.at(idx[i]), mem: p.mem ? idx.every((v, i) => v === idx[0] + i) ? this.shift(p.mem, idx[0]) : { scattered: true } : undefined }, readonly: x.readonly || !distinct, sym: x.sym }; }
      const v = this.load(x); return { t: type, v: idx.map((i) => v[i]), readonly: true };
    }
    shift(m, off) { return { arr: m.arr, off: m.off + off, dyn: m.dyn }; }
    part(x, type, off) { if (x.place && !x.v) { const p = x.place; return { t: type, place: p.mem && p.mem.arr ? this.mem(p.mem.arr, p.mem.off + off, p.mem.dyn) : { at: (i) => p.at(off + i) }, readonly: x.readonly, sym: x.sym }; } return { t: type, v: this.load(x).slice(off, off + type.n), readonly: true }; }
    index(x, e) {
      const t = x.t, i = this.expr(e.index); if (i.t !== T.int && i.t !== T.uint) this.fail(e, "'[]' : integer expression required");
      const of = t.k === 'array' ? t.of : t.k === 'mat' ? vecOf('f', t.r) : t.k === 'vec' ? SCALARS[t.base] : null, len = t.k === 'array' ? t.len : t.k === 'mat' ? t.c : t.n; if (!of) this.fail(e, "'[]' : not an array, matrix or vector");
      const s = this.load(i)[0]; if (/^\d+$/.test(s)) { if (+s >= len) this.fail(e, `'[]' : index ${s} is out of range`); return this.part(x, of, +s * of.n); }
      const at = this.temp(`CI(${s},${len})`);
      if (x.place && x.place.mem && x.place.mem.arr) { const m = x.place.mem, dyn = this.temp(`${m.dyn === null ? '' : m.dyn + '+'}${at}*${of.n}`); return { t: of, place: this.mem(m.arr, m.off, dyn), readonly: x.readonly, sym: x.sym }; }
      const v = x.place && !x.v ? Array.from({ length: t.n }, (_, k) => x.place.at(k)) : this.atoms(x);
      const pick = (k) => { let out = v[(len - 1) * of.n + k]; for (let n = len - 2; n >= 0; n--) out = `${at}===${n}?${v[n * of.n + k]}:${out}`; return `(${out})`; };
      if (!x.place || x.v) { const picked = []; for (let k = 0; k < of.n; k++) picked.push(pick(k)); return { t: of, v: picked, readonly: true }; }
      return { t: of, place: { at: pick, pick: { at, v, n: of.n, len } }, readonly: x.readonly, sym: x.sym };
    }
    conditional(e) {
      const c = this.bool(e.c), [a, ca] = this.capture(() => this.expr(e.a)), [b, cb] = this.capture(() => this.expr(e.b));
      if (!same(a.t, b.t)) this.fail(e, `'?:' : types '${a.t.name}' and '${b.t.name}' differ`);
      if (hasArray(a.t) || a.t.k === 'sampler') this.fail(e, "'?:' : wrong operand");
      const cond = ATOM.test(c) ? c : this.temp(c);
      const [va, la] = this.capture(() => this.load(a)), [vb, lb] = this.capture(() => this.load(b));
      if (!ca.length && !cb.length && !la.length && !lb.length) return { t: a.t, v: va.map((s, i) => `(${cond}?${s}:${vb[i]})`) };
      const names = va.map(() => 't' + this.temps++); this.emit(`let ${names.join(',')};`); this.emit(`if(${cond}){`); this.lines.push(...ca, ...la); names.forEach((n, i) => this.emit(`${n}=${va[i]};`)); this.emit('}else{'); this.lines.push(...cb, ...lb); names.forEach((n, i) => this.emit(`${n}=${vb[i]};`)); this.emit('}');
      return { t: a.t, v: names };
    }
    assign(e) {
      const value = (x) => e.op === '=' ? this.expr(e.b) : null;
      if (e.op === '=') { const b = value(), right = effects(e.a) || hasArray(b.t) ? b : this.frozen(b), x = this.lvalue(e.a); this.put(e, x, right); return hasArray(right.t) ? { t: x.t, place: x.place } : right; }
      const b = this.frozen(this.expr(e.b)), x = this.lvalue(e.a), result = this.frozen(this.arith(e, e.op.slice(0, -1), { t: x.t, v: this.load({ t: x.t, place: x.place }) }, b)); this.put(e, x, result); return result;
    }
    put(e, x, value) {
      const pick = x.place.pick; if (!pick) { this.store(e, x.place, x.t, value); return; }
      if (!same(x.t, value.t)) this.fail(e, `'=' : cannot convert from '${value.t.name}' to '${x.t.name}'`);
      const v = this.frozen(value).v; this.emit(`switch(${pick.at}){`); for (let n = 0; n < pick.len; n++) this.emit(`case ${n}:${v.map((s, k) => `${pick.v[n * pick.n + k]}=${s};`).join('')}break;`); this.emit('}');
    }
    binary(e) {
      if (e.op === '&&' || e.op === '||' || e.op === '^^') {
        const a = this.bool(e.a), [b, code] = this.capture(() => this.bool(e.b)); if (e.op === '^^') { const left = effects(e.b) ? this.temp(a) : a; this.lines.push(...code); return { t: T.bool, v: [`(${left}!==${b})`] }; }
        if (!code.length) return { t: T.bool, v: [`(${a}${e.op}${b})`] };
        const name = 't' + this.temps++; this.emit(`let ${name}=${a};`); this.emit(`if(${e.op === '&&' ? '' : '!'}${name}){`); this.lines.push(...code); this.emit(`${name}=${b};}`); return { t: T.bool, v: [name] };
      }
      const [a, b] = this.list([e.a, e.b]);
      if (e.op === '==' || e.op === '!=') { if (!same(a.t, b.t)) this.fail(e, `'${e.op}' : wrong operand types '${a.t.name}' and '${b.t.name}'`); const va = this.load(a), vb = this.load(b); const s = va.map((x, i) => `${x}===${vb[i]}`).join('&&'); return { t: T.bool, v: [e.op === '==' ? `(${s})` : `(!(${s}))`] }; }
      if (['<', '>', '<=', '>='].includes(e.op)) { if (!same(a.t, b.t) || a.t.k !== 'scalar' || a.t.base === 'b') this.fail(e, `'${e.op}' : wrong operand types '${a.t.name}' and '${b.t.name}'`); return { t: T.bool, v: [`(${this.load(a)[0]}${e.op}${this.load(b)[0]})`] }; }
      return this.arith(e, e.op, a, b);
    }
    op(op, base, a, b) {
      if (base === 'f') return `(${a}${op}${b})`;
      const u = base === 'u';
      switch (op) { case '*': return u ? `(Math.imul(${a},${b})>>>0)` : `Math.imul(${a},${b})`; case '/': case '%': return u ? `(${a}${op}${b}>>>0)` : `(${a}${op}${b}|0)`; case '>>': return u ? `(${a}>>>${b})` : `(${a}>>${b})`; default: return u ? `(${a}${op}${b}>>>0)` : `(${a}${op}${b}|0)`; }
    }
    arith(e, op, a, b) {
      const bad = () => this.fail(e, `'${op}' : wrong operand types '${a.t.name}' and '${b.t.name}'`), ta = a.t, tb = b.t;
      if (!ta.base || !tb.base || ta.base === 'b' || tb.base === 'b' || ta.base === 's' || ta.k === 'array' || tb.k === 'array') bad();
      const shift = op === '<<' || op === '>>'; if (shift || ['%', '&', '|', '^'].includes(op)) { if (ta.base === 'f' || tb.base === 'f') bad(); } if (!shift && ta.base !== tb.base) bad();
      if (op === '*' && (ta.k === 'mat' || tb.k === 'mat') && ta.k !== 'scalar' && tb.k !== 'scalar') {
        if (ta.k === 'mat' && tb.k === 'vec') { if (ta.c !== tb.n) bad(); const m = this.atoms(a), v = this.atoms(b), out = []; for (let r = 0; r < ta.r; r++) out.push('(' + v.map((x, c) => `${m[c * ta.r + r]}*${x}`).join('+') + ')'); return { t: vecOf('f', ta.r), v: out }; }
        if (ta.k === 'vec') { if (tb.r !== ta.n) bad(); const v = this.atoms(a), m = this.atoms(b), out = []; for (let c = 0; c < tb.c; c++) out.push('(' + v.map((x, r) => `${x}*${m[c * tb.r + r]}`).join('+') + ')'); return { t: vecOf('f', tb.c), v: out }; }
        if (ta.c !== tb.r) bad(); const x = this.atoms(a), y = this.atoms(b), out = []; for (let c = 0; c < tb.c; c++) for (let r = 0; r < ta.r; r++) { const s = []; for (let k = 0; k < ta.c; k++) s.push(`${x[k * ta.r + r]}*${y[c * tb.r + k]}`); out.push(`(${s.join('+')})`); } return { t: T[`mat${tb.c}x${ta.r}`], v: out };
      }
      if (ta.k === 'scalar' && tb.k === 'scalar') return { t: ta, v: [this.op(op, ta.base, this.load(a)[0], this.load(b)[0])] };
      if (tb.k === 'scalar') { const y = this.atoms(b)[0]; return { t: ta, v: this.load(a).map((x) => this.op(op, ta.base, x, y)) }; }
      if (ta.k === 'scalar') { if (shift) bad(); const x = this.atoms(a)[0]; return { t: tb, v: this.load(b).map((y) => this.op(op, ta.base, x, y)) }; }
      if (ta.n !== tb.n || ta.k !== tb.k || ta.k === 'mat' && ta !== tb) bad(); const y = this.load(b); return { t: ta, v: this.load(a).map((x, i) => this.op(op, ta.base, x, y[i])) };
    }
    convert(s, from, to) {
      if (from === to) return s;
      if (to === 'b') return `(${s}!==0)`; if (from === 'b') return `(${s}?1:0)`;
      if (to === 'f') return s; if (to === 'i') return `(${s}|0)`; return `(${s}>>>0)`;
    }
    construct(e) {
      const t = e.type, xs = this.list(e.args);
      if (t.k === 'array') { if (xs.length !== t.len) this.fail(e, 'wrong number of array elements'); const place = this.mem(this.memory_(t.n), 0); xs.forEach((x, i) => this.store(e, this.mem(place.mem.arr, i * t.of.n), t.of, x)); return { t, place, readonly: true }; }
      if (t.k === 'struct') { if (xs.length !== t.fields.length) this.fail(e, `'${t.name}' : wrong number of fields`); if (hasArray(t)) { const arr = this.memory_(t.n); let off = 0; t.fields.forEach((f, i) => { this.store(e, this.mem(arr, off), f.type, xs[i]); off += f.type.n; }); return { t, place: this.mem(arr, 0), readonly: true }; } xs.forEach((x, i) => { if (!same(x.t, t.fields[i].type)) this.fail(e, `'${t.name}' : wrong type of field`); }); return { t, v: xs.flatMap((x) => this.load(x)) }; }
      if (!xs.length || t.k === 'sampler' || t.k === 'void') this.fail(e, 'wrong constructor arguments');
      for (const x of xs) if (!x.t.base || x.t.base === 's') this.fail(e, 'wrong constructor arguments');
      if (t.k === 'mat' && xs.length === 1 && xs[0].t.k === 'mat') { const m = this.atoms(xs[0]), f = xs[0].t, out = []; for (let c = 0; c < t.c; c++) for (let r = 0; r < t.r; r++) out.push(c < f.c && r < f.r ? m[c * f.r + r] : c === r ? '1' : '0'); return { t, v: out }; }
      if (xs.length === 1 && xs[0].t.k === 'scalar') { const v = this.convert(t.n > 1 ? this.atoms(xs[0])[0] : this.load(xs[0])[0], xs[0].t.base, t.base); if (t.n === 1) return { t, v: [v] }; const s = ATOM.test(v) ? v : this.temp(v); if (t.k === 'mat') { const out = []; for (let c = 0; c < t.c; c++) for (let r = 0; r < t.r; r++) out.push(c === r ? s : '0'); return { t, v: out }; } return { t, v: Array(t.n).fill(s) }; }
      const v = xs.flatMap((x) => this.load(x).map((s) => this.convert(s, x.t.base, t.base))); if (v.length < t.n) this.fail(e, 'not enough data for construction'); return { t, v: v.slice(0, t.n) };
    }
    call(e) {
      if (e.type) return this.construct(e);
      const known = this.byName && this.byName.get(e.name);
      if (known) {
        const guess = e.args.map((a) => this.capture(() => { const mem = this.memory.length, t = this.expr(a).t; this.memory.length = mem; return t; })[0]);
        const f = known.find((k) => k.params.length === guess.length && k.params.every((p, i) => same(p.type, guess[i]))); if (f) return this.userCall(e, f); if (!(e.name in BUILTINS)) this.fail(e, `'${e.name}' : no matching overloaded function found`);
      }
      const builtin = Object.hasOwn(BUILTINS, e.name) ? BUILTINS[e.name] : null; if (!builtin) this.fail(e, `'${e.name}' : no matching overloaded function found`);
      const xs = this.list(e.args), out = builtin(this, xs, e); if (!out) this.fail(e, `'${e.name}' : no matching overloaded function found`); return out;
    }
    userCall(e, f) {
      if (this.current) this.current.calls.add(f); else if (this.scopes.length < 3) this.fail(e, 'functions cannot be called here');
      const args = [], backs = [];
      f.params.forEach((p, i) => {
        const later = e.args.slice(i + 1).some(effects);
        if (p.dir === 'in') { let x = this.expr(e.args[i]); if (f.mems[i]) { this.store(e, this.mem(f.mems[i], 0), p.type, x); return; } if (later && p.type.k !== 'sampler') x = this.frozen(x); args.push(...this.load(x)); return; }
        const x = this.lvalue(e.args[i]); backs.push([x, p, i]);
        if (p.dir === 'inout') { if (f.mems[i]) this.store(e, this.mem(f.mems[i], 0), p.type, { t: x.t, place: x.place }); else args.push(...this.frozen({ t: x.t, place: x.place }).v); } else if (f.mems[i]) this.emit(`${f.mems[i]}.fill(0);`);
      });
      const call = `${f.js}(${args.join(',')})`; let result;
      if (f.ret.n === 1 && !hasArray(f.ret)) result = { t: f.ret, v: [this.temp(call)] };
      else { this.emit(`${call};`); if (f.ret.k === 'void') result = { t: T.void, v: [] }; else if (hasArray(f.ret)) { const place = this.mem(this.memory_(f.ret.n), 0); this.store(e, place, f.ret, { t: f.ret, place: this.mem('G', f.out) }); result = { t: f.ret, place, readonly: true }; } else result = this.frozen({ t: f.ret, place: this.mem('G', f.out) }); }
      for (const [x, p, i] of backs) this.put(e, x, hasArray(p.type) ? { t: p.type, place: this.mem('G', f.out + f.slots[i]) } : this.frozen({ t: p.type, place: this.mem('G', f.out + f.slots[i]) }));
      return result;
    }
  }

  // ---- Built-in functions ----
  const BUILTINS = Object.create(null);
  const floats = (xs) => xs.every((x) => x.t.base === 'f' && (x.t.k === 'scalar' || x.t.k === 'vec'));
  // Applies a formula to each component; single numbers stretch to fit.
  const each = (names, count, formula, kinds = 'f', many = true) => {
    for (const name of names.split(' ')) { const before = BUILTINS[name]; BUILTINS[name] = (g, xs, e) => {
      if (xs.length === count && xs.every((x) => x.t.k === 'scalar' || x.t.k === 'vec') && xs.every((x) => kinds.includes(x.t.base) && x.t.base === xs[0].t.base)) {
        const n = Math.max(...xs.map((x) => x.t.n)); if (xs.every((x) => x.t.n === n || x.t.n === 1)) { const v = xs.map((x) => many || x.t.n < n ? g.atoms(x) : g.load(x)), out = []; for (let i = 0; i < n; i++) out.push(formula(...v.map((s) => s.length === 1 ? s[0] : s[i]), xs[0].t.base, g)); return { t: vecOf(xs[0].t.base, n), v: out }; }
      }
      return before ? before(g, xs, e) : null;
    }; }
  };
  for (const name of 'sin cos tan asin acos atan sinh cosh tanh asinh acosh atanh exp log exp2 log2 sqrt floor ceil trunc'.split(' ')) { const js = name === 'exp2' ? (a) => `Math.pow(2,${a})` : (a) => `Math.${name}(${a})`; each(name, 1, js, 'f', false); }
  each('radians', 1, (a) => `(${a}*0.017453292519943295)`, 'f', false); each('degrees', 1, (a) => `(${a}*57.29577951308232)`, 'f', false);
  each('atan', 2, (a, b) => `Math.atan2(${a},${b})`, 'f', false); each('pow', 2, (a, b) => `Math.pow(${a},${b})`, 'f', false); each('inversesqrt', 1, (a) => `(1/Math.sqrt(${a}))`, 'f', false);
  each('abs', 1, (a) => `Math.abs(${a})`, 'fi', false); each('sign', 1, (a) => `(${a}>0?1:${a}<0?-1:0)`, 'fi'); each('fract', 1, (a) => `(${a}-Math.floor(${a}))`); each('round', 1, (a) => `Math.floor(${a}+0.5)`, 'f', false); each('roundEven', 1, (a) => `RE(${a})`, 'f', false);
  each('mod', 2, (a, b) => `(${a}-${b}*Math.floor(${a}/${b}))`); each('min', 2, (a, b) => `(${b}<${a}?${b}:${a})`, 'fiu'); each('max', 2, (a, b) => `(${a}<${b}?${b}:${a})`, 'fiu'); each('clamp', 3, (x, a, b) => `(${x}<${a}?${a}:${x}>${b}?${b}:${x})`, 'fiu');
  each('mix', 3, (a, b, t) => `(${a}+(${b}-${a})*${t})`); each('step', 2, (a, x) => `(${x}<${a}?0:1)`); each('smoothstep', 3, (a, b, x) => `SS(${a},${b},${x})`, 'f', false); each('fma', 3, (a, b, c) => `(${a}*${b}+${c})`, 'f', false);
  { const mix = BUILTINS.mix; BUILTINS.mix = (g, xs, e) => { if (xs.length === 3 && xs[2].t.base === 'b' && same(xs[0].t, xs[1].t) && xs[2].t.n === xs[0].t.n) { const [a, b, c] = xs.map((x) => g.load(x)); return { t: xs[0].t, v: a.map((s, i) => `(${c[i]}?${b[i]}:${s})`) }; } return mix(g, xs, e); }; }
  BUILTINS.modf = (g, xs, e) => { if (!floats(xs) || xs.length !== 2) return null; const a = g.frozen(xs[0]), whole = g.frozen({ t: a.t, v: a.v.map((s) => `Math.trunc(${s})`) }); g.put(e, g.lvalue(e.args[1]), whole); return { t: a.t, v: a.v.map((s, i) => `(${s}-${whole.v[i]})`) }; };
  each('isnan', 1, (a) => `Number.isNaN(${a})`, 'f', false); each('isinf', 1, (a) => `(${a}===Infinity||${a}===-Infinity)`);
  for (const name of ['isnan', 'isinf']) { const f = BUILTINS[name]; BUILTINS[name] = (g, xs, e) => { const x = f(g, xs, e); return x && { t: vecOf('b', x.t.n), v: x.v }; }; }
  const reinterpret = (name, from, to, js) => { BUILTINS[name] = (g, xs) => xs.length === 1 && xs[0].t.base === from ? { t: vecOf(to, xs[0].t.n), v: g.load(xs[0]).map((s) => `${js}(${s})`) } : null; };
  reinterpret('floatBitsToInt', 'f', 'i', 'F2I'); reinterpret('floatBitsToUint', 'f', 'u', 'F2U'); reinterpret('intBitsToFloat', 'i', 'f', 'I2F'); reinterpret('uintBitsToFloat', 'u', 'f', 'I2F');
  for (const name of ['packSnorm2x16', 'packUnorm2x16', 'packHalf2x16']) BUILTINS[name] = (g, xs) => xs.length === 1 && xs[0].t === T.vec2 ? { t: T.uint, v: [`${name}(${g.load(xs[0]).join(',')})`] } : null;
  for (const name of ['unpackSnorm2x16', 'unpackUnorm2x16', 'unpackHalf2x16']) BUILTINS[name] = (g, xs) => { if (xs.length !== 1 || xs[0].t !== T.uint) return null; g.emit(`${name}(${g.load(xs[0])[0]});`); return g.frozen({ t: T.vec2, v: ['R[0]', 'R[1]'] }); };
  const dot = (a, b) => `(${a.map((s, i) => `${s}*${b[i]}`).join('+')})`;
  BUILTINS.dot = (g, xs) => floats(xs) && xs.length === 2 && same(xs[0].t, xs[1].t) ? { t: T.float, v: [dot(g.load(xs[0]), g.load(xs[1]))] } : null;
  BUILTINS.length = (g, xs) => { if (!floats(xs) || xs.length !== 1) return null; const a = g.atoms(xs[0]); return { t: T.float, v: [a.length === 1 ? `Math.abs(${a[0]})` : `Math.sqrt${dot(a, a)}`] }; };
  BUILTINS.distance = (g, xs) => { if (!floats(xs) || xs.length !== 2 || !same(xs[0].t, xs[1].t)) return null; const b = g.load(xs[1]), d = g.atoms({ t: xs[0].t, v: g.load(xs[0]).map((s, i) => `(${s}-${b[i]})`) }); return { t: T.float, v: [`Math.sqrt${dot(d, d)}`] }; };
  BUILTINS.normalize = (g, xs) => { if (!floats(xs) || xs.length !== 1) return null; const a = g.atoms(xs[0]); if (a.length === 1) return { t: T.float, v: [`(${a[0]}<0?-1:1)`] }; const k = g.temp(`1/Math.sqrt${dot(a, a)}`); return { t: xs[0].t, v: a.map((s) => `(${s}*${k})`) }; };
  BUILTINS.cross = (g, xs) => { if (xs.length !== 2 || xs[0].t !== T.vec3 || xs[1].t !== T.vec3) return null; const a = g.atoms(xs[0]), b = g.atoms(xs[1]); return { t: T.vec3, v: [[1, 2], [2, 0], [0, 1]].map(([i, j]) => `(${a[i]}*${b[j]}-${a[j]}*${b[i]})`) }; };
  BUILTINS.reflect = (g, xs) => { if (!floats(xs) || xs.length !== 2 || !same(xs[0].t, xs[1].t)) return null; const i = g.atoms(xs[0]), n = g.atoms(xs[1]), k = g.temp(`2*${dot(n, i)}`); return { t: xs[0].t, v: i.map((s, x) => `(${s}-${k}*${n[x]})`) }; };
  BUILTINS.refract = (g, xs) => { if (!floats(xs) || xs.length !== 3 || xs[2].t !== T.float) return null; const i = g.atoms(xs[0]), n = g.atoms(xs[1]), eta = g.atoms(xs[2])[0], d = g.temp(dot(n, i)), k = g.temp(`1-${eta}*${eta}*(1-${d}*${d})`), m = g.temp(`${k}<0?0:${eta}*${d}+Math.sqrt(${k})`); return { t: xs[0].t, v: i.map((s, x) => `(${k}<0?0:${eta}*${s}-${m}*${n[x]})`) }; };
  BUILTINS.faceforward = (g, xs) => { if (!floats(xs) || xs.length !== 3) return null; const n = g.atoms(xs[0]), d = g.temp(dot(g.load(xs[2]), g.load(xs[1]))); return { t: xs[0].t, v: n.map((s) => `(${d}<0?${s}:-${s})`) }; };
  BUILTINS.matrixCompMult = (g, xs) => { if (xs.length !== 2 || xs[0].t.k !== 'mat' || xs[0].t !== xs[1].t) return null; const b = g.load(xs[1]); return { t: xs[0].t, v: g.load(xs[0]).map((s, i) => `(${s}*${b[i]})`) }; };
  BUILTINS.outerProduct = (g, xs) => { if (!floats(xs) || xs.length !== 2) return null; const c = g.atoms(xs[0]), r = g.atoms(xs[1]), out = []; for (const y of r) for (const x of c) out.push(`(${x}*${y})`); return { t: T[`mat${r.length}x${c.length}`], v: out }; };
  BUILTINS.transpose = (g, xs) => { const t = xs[0] && xs[0].t; if (xs.length !== 1 || t.k !== 'mat') return null; const m = g.load(xs[0]), out = []; for (let r = 0; r < t.r; r++) for (let c = 0; c < t.c; c++) out.push(m[c * t.r + r]); return { t: T[`mat${t.r}x${t.c}`], v: out }; };
  const minor = (m, n, c, r) => { const out = []; for (let x = 0; x < n; x++) if (x !== c) for (let y = 0; y < n; y++) if (y !== r) out.push(m[x * n + y]); return out; };
  const det = (g, m, n) => n === 1 ? m[0] : n === 2 ? `(${m[0]}*${m[3]}-${m[2]}*${m[1]})` : `(${Array.from({ length: n }, (_, c) => `${c % 2 ? '-' : c ? '+' : ''}${m[c * n]}*${g.temp(det(g, minor(m, n, c, 0), n - 1))}`).join('')})`;
  BUILTINS.determinant = (g, xs) => { const t = xs[0] && xs[0].t; return xs.length === 1 && t.k === 'mat' && t.c === t.r ? { t: T.float, v: [det(g, g.atoms(xs[0]), t.c)] } : null; };
  BUILTINS.inverse = (g, xs) => { const t = xs[0] && xs[0].t; if (xs.length !== 1 || t.k !== 'mat' || t.c !== t.r) return null; const n = t.c, m = g.atoms(xs[0]), k = g.temp(`1/${det(g, m, n)}`), out = []; for (let c = 0; c < n; c++) for (let r = 0; r < n; r++) out.push(`(${(c + r) % 2 ? '-' : ''}${g.temp(det(g, minor(m, n, r, c), n - 1))}*${k})`); return { t, v: out }; };
  for (const [name, op] of [['lessThan', '<'], ['lessThanEqual', '<='], ['greaterThan', '>'], ['greaterThanEqual', '>='], ['equal', '==='], ['notEqual', '!==']]) BUILTINS[name] = (g, xs) => { if (xs.length !== 2 || xs[0].t.k !== 'vec' || !same(xs[0].t, xs[1].t)) return null; const b = g.load(xs[1]); return { t: vecOf('b', xs[0].t.n), v: g.load(xs[0]).map((s, i) => `(${s}${op}${b[i]})`) }; };
  for (const [name, op] of [['any', '||'], ['all', '&&']]) BUILTINS[name] = (g, xs) => xs.length === 1 && xs[0].t.k === 'vec' && xs[0].t.base === 'b' ? { t: T.bool, v: [`(${g.load(xs[0]).join(op)})`] } : null;
  BUILTINS.not = (g, xs) => xs.length === 1 && xs[0].t.k === 'vec' && xs[0].t.base === 'b' ? { t: xs[0].t, v: g.load(xs[0]).map((s) => `(!${s})`) } : null;
  for (const [name, js] of [['dFdx', 'DX'], ['dFdy', 'DY'], ['fwidth', 'DW']]) BUILTINS[name] = (g, xs) => { if (g.stage !== 'fragment' || !floats(xs) || xs.length !== 1) return null; g.derivatives = true; return { t: xs[0].t, v: g.load(xs[0]).map((s) => g.temp(`${js}(${s})`)) }; };

  // ---- Textures ----
  const SIZE = { '2D': 2, Cube: 3, '3D': 3, '2DArray': 3 };
  const sampled = (g, sampler, code) => { g.emit(`${code};`); const t = sampler.t; return t.shadow ? { t: T.float, v: [g.temp('R[0]')] } : g.frozen({ t: vecOf(t.out, 4), v: ['R[0]', 'R[1]', 'R[2]', 'R[3]'] }); };
  // mode: 0 chooses the level itself, with a bias; 1 is given it; 2 is given derivatives.
  const texture = (names, shapes, { proj = 0, lod = false, grad = false, offset = false, coords = null } = {}) => {
    for (const name of names.split(' ')) { const before = BUILTINS[name]; BUILTINS[name] = (g, xs, e) => {
      const s = xs[0]; if (!s || s.t.k !== 'sampler' || !shapes.includes(s.t.shape)) return before ? before(g, xs, e) : null;
      const size = SIZE[s.t.shape], sampler = g.load(s)[0], rest = xs.slice(1); const p = rest.shift(); if (!p || p.t.base !== 'f') return before ? before(g, xs, e) : null;
      let c = g.atoms(p), ref = '0'; const want = coords ?? (proj ? -1 : s.t.shadow ? Math.max(size + 1, 3) : size);
      if (want >= 0 && p.t.n !== want && !(coords === null && s.t.shadow && s.t.shape === 'Cube' && p.t.n === 4)) return before ? before(g, xs, e) : null;
      if (proj) { const q = c[c.length - 1]; if (c.length < size + 1) return before ? before(g, xs, e) : null; if (s.t.shadow) ref = g.temp(`${c[2]}/${q}`); c = c.slice(0, size).map((x) => g.temp(`${x}/${q}`)); } else if (s.t.shadow) { ref = c[c.length - 1]; c = c.slice(0, size); }
      let mode = 0, extra = ['0'], shift = ['0', '0', '0'];
      if (lod) { const l = rest.shift(); if (!l || l.t !== T.float) return null; mode = 1; extra = [g.load(l)[0]]; }
      if (grad) { const dx = rest.shift(), dy = rest.shift(); if (!dx || !dy) return null; mode = 2; extra = [`GL${size}(${sampler},${[...g.load(dx), ...g.load(dy)].join(',')})`]; mode = 1; }
      if (offset) { const o = rest.shift(); if (!o || o.t.base !== 'i') return null; g.load(o).forEach((x, i) => { shift[i] = x; }); }
      if (!lod && !grad && rest.length) { const b = rest.shift(); if (b.t !== T.float) return null; extra = [g.load(b)[0]]; }
      if (rest.length) return null;
      if (mode === 0 && g.stage === 'fragment') g.samplesLevels = true;
      const xyz = [...c, '0'].slice(0, 3); while (xyz.length < 3) xyz.push('0');
      return sampled(g, s, `TX(${sampler},${xyz.join(',')},${g.stage === 'vertex' && mode === 0 ? 1 : mode},${extra[0]},${shift.join(',')},${ref})`);
    }; }
  };
  texture('texture2D', ['2D']); texture('texture2DProj', ['2D'], { proj: 1 }); texture('textureCube', ['Cube']);
  texture('texture2DLod texture2DLodEXT', ['2D'], { lod: true }); texture('texture2DProjLod texture2DProjLodEXT', ['2D'], { proj: 1, lod: true }); texture('textureCubeLod textureCubeLodEXT', ['Cube'], { lod: true });
  texture('texture2DGradEXT', ['2D'], { grad: true }); texture('textureCubeGradEXT', ['Cube'], { grad: true }); texture('texture2DProjGradEXT', ['2D'], { proj: 1, grad: true });
  const ALL = ['2D', 'Cube', '3D', '2DArray'];
  texture('texture', ALL); texture('textureLod', ALL, { lod: true }); texture('textureGrad', ALL, { grad: true }); texture('textureOffset', ALL, { offset: true }); texture('textureLodOffset', ALL, { lod: true, offset: true }); texture('textureGradOffset', ALL, { grad: true, offset: true });
  texture('textureProj', ['2D', '3D'], { proj: 1 }); texture('textureProjLod', ['2D', '3D'], { proj: 1, lod: true }); texture('textureProjGrad', ['2D', '3D'], { proj: 1, grad: true }); texture('textureProjOffset', ['2D', '3D'], { proj: 1, offset: true });
  for (const name of ['texelFetch', 'texelFetchOffset']) BUILTINS[name] = (g, xs) => { const s = xs[0]; if (!s || s.t.k !== 'sampler' || xs.length < 3 || xs[1].t.base !== 'i') return null; const p = g.load(xs[1]), o = xs[3] ? g.load(xs[3]) : ['0', '0', '0'], at = p.map((v, i) => xs[3] && o[i] ? `${v}+${o[i]}` : v); return sampled(g, s, `TF(${g.load(s)[0]},${at[0]},${at[1]},${at[2] || '0'},${g.load(xs[2])[0]})`); };
  BUILTINS.textureSize = (g, xs) => { const s = xs[0]; if (!s || s.t.k !== 'sampler' || xs.length !== 2) return null; g.emit(`TS(${g.load(s)[0]},${g.load(xs[1])[0]});`); const n = s.t.shape === 'Cube' ? 2 : SIZE[s.t.shape]; return g.frozen({ t: vecOf('i', n), v: ['R[0]', 'R[1]', 'R[2]'].slice(0, n) }); };

  // ---- Interface ----
  const es3 = new Set('texture textureLod textureGrad textureProj textureOffset texelFetch textureSize transpose inverse determinant outerProduct sinh cosh tanh round roundEven trunc isnan isinf floatBitsToInt uintBitsToFloat'.split(' '));
  function compile(source, stage, enabled) {
    try {
      const { tokens, version } = preprocess(source, stage, enabled), bad = tokens.find((t) => t.t === 'bad'); if (bad) throw new Fault(bad.line, `'${bad.v}' : unexpected character`);
      const unit = new Parser(tokens).unit(), gen = new Gen(stage, unit, version, new Map()); gen.enabled = enabled; gen.run();
      return { ok: true, log: '', stage, unit, version, gen, enabled };
    } catch (error) {
      if (error instanceof Fault) return { ok: false, log: `ERROR: 0:${error.line}: ${error.message}\n` };
      if (error instanceof RangeError) return { ok: false, log: 'ERROR: 0:1: the shader is too complex\n' };
      throw error;
    }
  }
  // Generates both stages against one set of uniforms.
  function link(vertex, fragment) {
    if (vertex.version !== fragment.version) return { ok: false, log: 'Versions of linked shaders have to match.' };
    try {
      const uniforms = new Map(), v = new Gen('vertex', vertex.unit, vertex.version, uniforms), f = new Gen('fragment', fragment.unit, fragment.version, uniforms); v.enabled = vertex.enabled; f.enabled = fragment.enabled; const vs = v.run(), fs = f.run();
      const varyings = []; let at = 0;
      for (const input of f.inputs) {
        const output = v.outputs.find((o) => o.name === input.name);
        if (!output) { if (f.used.has(input.name)) return { ok: false, log: `FRAGMENT varying ${input.name} does not match any VERTEX varying` }; continue; }
        if (!same(output.type, input.type)) return { ok: false, log: `Types of varying '${input.name}' differ between VERTEX and FRAGMENT shaders.` };
        varyings.push({ name: input.name, type: input.type, n: input.type.n, from: output.at, to: input.at, flat: input.flat || output.flat, at }); at += input.type.n;
      }
      const used = new Set([...v.used, ...f.used]);
      return { ok: true, log: '', vs, fs, v, f, uniforms, slots: uniforms.size_ || 0, varyings, varyingSize: at, used };
    } catch (error) { if (error instanceof Fault) return { ok: false, log: `ERROR: 0:${error.line}: ${error.message}\n` }; throw error; }
  }
  return { compile, link, T, LAYOUT, baseAt, es3 };
})
