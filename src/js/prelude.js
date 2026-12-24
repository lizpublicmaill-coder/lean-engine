'use strict';

/*
 * lean-engine M3 browser prelude.
 *
 * Plain ES2020 script evaluated once per document inside QuickJS before any
 * page script. It builds the browser environment (window, document, DOM
 * wrapper classes, events, timers, storage, fetch, ...) on top of the native
 * bridge object `globalThis.__lean`.
 *
 * Only this file and the `__lean` contract in docs/m3-js-contract.md are
 * relevant; nothing here touches Rust directly.
 */
(function (global) {
  const L = global.__lean;

  // ======================================================================
  // Small helpers
  // ======================================================================

  function domError(name, message) {
    const e = new Error(message);
    e.name = name;
    return e;
  }

  function reportError(prefix, e) {
    const msg = (e && e.message) || String(e);
    consoleObj.error(prefix + msg);
  }

  // Parent id that is exposed as `parentNode`/`parentElement`: only elements
  // and the document itself count. The RcDom root (a document node that is
  // not our document id) and node 0 are hidden.
  function parentIdOf(id) {
    if (id === L.documentId) return 0;
    const pid = L.parentNode(id);
    if (!pid || pid === id) return 0;
    const pt = L.nodeType(pid);
    if (pt === 1) return pid;
    if (pt === 9 && pid === L.documentId) return pid;
    return 0;
  }

  // Collect all descendant element ids in document order (root excluded).
  function walkElements(rootId, out) {
    let c = L.firstChild(rootId);
    let guard = 0;
    while (c && guard++ < 1000000) {
      if (L.nodeType(c) === 1) {
        out.push(c);
        walkElements(c, out);
      }
      const n = L.nextSibling(c);
      if (!n || n === c) break;
      c = n;
    }
  }

  // Concatenated text of all descendant text nodes.
  function collectText(id) {
    let out = '';
    let c = L.firstChild(id);
    let guard = 0;
    while (c && guard++ < 1000000) {
      const t = L.nodeType(c);
      if (t === 3) {
        const d = L.textData(c);
        if (d != null) out += String(d);
      } else if (t === 1 || t === 9) {
        out += collectText(c);
      }
      const n = L.nextSibling(c);
      if (!n || n === c) break;
      c = n;
    }
    return out;
  }

  function camelToKebab(prop) {
    if (prop.indexOf('--') === 0) return prop;
    if (prop === 'cssFloat') return 'float';
    let prefix = '';
    let rest = prop;
    if (/^Webkit[A-Z]/.test(prop)) {
      prefix = '-webkit';
      rest = prop.slice(6);
    } else if (/^Moz[A-Z]/.test(prop)) {
      prefix = '-moz';
      rest = prop.slice(3);
    } else if (/^ms[A-Z]/.test(prop)) {
      prefix = '-ms';
      rest = prop.slice(2);
    }
    return prefix + rest.replace(/[A-Z]/g, function (m) { return '-' + m.toLowerCase(); });
  }

  function kebabToCamel(name) {
    return name.replace(/-([a-z0-9])/g, function (m, c) { return c.toUpperCase(); });
  }

  // ======================================================================
  // Events
  // ======================================================================

  const listenerStores = new WeakMap();

  function parseListenerOptions(options) {
    if (typeof options === 'boolean') return { capture: options, once: false };
    if (options && typeof options === 'object') {
      return { capture: !!options.capture, once: !!options.once };
    }
    return { capture: false, once: false };
  }

  function getStore(target) {
    let store = listenerStores.get(target);
    if (!store) {
      store = new Map();
      listenerStores.set(target, store);
    }
    return store;
  }

  function addListener(target, type, listener, options) {
    if (listener == null) return;
    const kind = typeof listener;
    if (kind !== 'function' && kind !== 'object') return;
    const typeStr = String(type);
    const opts = parseListenerOptions(options);
    const store = getStore(target);
    let list = store.get(typeStr);
    if (!list) {
      list = [];
      store.set(typeStr, list);
    }
    for (let i = 0; i < list.length; i++) {
      const rec = list[i];
      if (!rec.removed && rec.listener === listener && rec.capture === opts.capture) return;
    }
    list.push({ listener: listener, capture: opts.capture, once: opts.once, removed: false });
  }

  function removeListener(target, type, listener, options) {
    if (listener == null) return;
    const opts = parseListenerOptions(options);
    const store = listenerStores.get(target);
    if (!store) return;
    const list = store.get(String(type));
    if (!list) return;
    for (let i = 0; i < list.length; i++) {
      const rec = list[i];
      if (!rec.removed && rec.listener === listener && rec.capture === opts.capture) {
        rec.removed = true;
        list.splice(i, 1);
        return;
      }
    }
  }

  class Event {
    constructor(type, init) {
      if (arguments.length < 1) {
        throw new TypeError("Failed to construct 'Event': 1 argument required, but only 0 present.");
      }
      if (init === null || init === undefined) init = {};
      this.type = String(type);
      this.bubbles = !!init.bubbles;
      this.cancelable = !!init.cancelable;
      this.composed = !!init.composed;
      this.target = null;
      this.currentTarget = null;
      this.eventPhase = 0;
      this.defaultPrevented = false;
      this.isTrusted = false;
      this.timeStamp = Date.now();
      this._stopPropagation = false;
      this._stopImmediate = false;
      this._path = [];
    }
    get srcElement() { return this.target; }
    get returnValue() { return !this.defaultPrevented; }
    set returnValue(v) { if (v === false) this.preventDefault(); }
    get cancelBubble() { return this._stopPropagation; }
    set cancelBubble(v) { if (v) this._stopPropagation = true; }
    preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
    stopPropagation() { this._stopPropagation = true; }
    stopImmediatePropagation() {
      this._stopPropagation = true;
      this._stopImmediate = true;
    }
    composedPath() { return this._path ? this._path.slice() : []; }
  }

  class CustomEvent extends Event {
    constructor(type, init) {
      if (arguments.length < 1) {
        throw new TypeError("Failed to construct 'CustomEvent': 1 argument required, but only 0 present.");
      }
      super(type, init);
      this.detail = (init && init.detail !== undefined) ? init.detail : null;
    }
  }

  class EventTarget {
    addEventListener(type, listener, options) { addListener(this, type, listener, options); }
    removeEventListener(type, listener, options) { removeListener(this, type, listener, options); }
    dispatchEvent(event) { return dispatch(this, event); }
  }

  // Build the propagation path: target -> ancestors -> document -> window.
  // The window is only part of the path when the chain reaches the document
  // (or when the target is the window itself).
  function buildPath(target) {
    if (target === global) return [global];
    const path = [target];
    let cur = target;
    let guard = 0;
    while (cur instanceof Node && guard++ < 100000) {
      if (cur instanceof Document) break;
      const pid = parentIdOf(cur._id);
      if (!pid) break;
      const pw = __wrap(pid);
      if (!pw) break;
      path.push(pw);
      cur = pw;
    }
    const last = path[path.length - 1];
    if (last instanceof Document) path.push(global);
    return path;
  }

  function invokeListeners(target, event, phase, capture, isTarget) {
    const store = listenerStores.get(target);
    if (!store) return;
    const list = store.get(event.type);
    if (!list || list.length === 0) return;
    const snapshot = list.slice();
    for (let i = 0; i < snapshot.length; i++) {
      if (event._stopImmediate) break;
      const rec = snapshot[i];
      if (rec.removed) continue;
      if (!isTarget && rec.capture !== capture) continue;
      if (rec.once) {
        rec.removed = true;
        const idx = list.indexOf(rec);
        if (idx >= 0) list.splice(idx, 1);
      }
      event.currentTarget = target;
      event.eventPhase = phase;
      try {
        if (typeof rec.listener === 'function') {
          rec.listener.call(target, event);
        } else if (rec.listener && typeof rec.listener.handleEvent === 'function') {
          rec.listener.handleEvent(event);
        }
      } catch (e) {
        reportError('Error in event listener: ', e);
      }
    }
  }

  const inlineCache = new Map();

  function compileInline(id, type, code) {
    const key = id + '\u0000' + type + '\u0000' + code;
    let fn = inlineCache.get(key);
    if (!fn) {
      fn = new Function('event', code);
      inlineCache.set(key, fn);
    }
    return fn;
  }

  function callHandler(node, event, fn) {
    event.currentTarget = node;
    try {
      const ret = fn.call(node, event);
      if (ret === false) event.preventDefault();
    } catch (e) {
      reportError('Error in event listener: ', e);
    }
  }

  // Run `on<type>` inline attribute and `on<type>` property handlers on a
  // node (elements, document, window).
  function runInlineHandlers(node, event) {
    if (event._stopImmediate) return;
    const type = event.type;
    if (node instanceof Element) {
      const code = L.getAttribute(node._id, 'on' + type);
      if (code != null && String(code).trim() !== '') {
        let fn = null;
        try {
          fn = compileInline(node._id, type, String(code));
        } catch (e) {
          reportError('Error in event listener: ', e);
        }
        if (fn) {
          callHandler(node, event, fn);
          if (event._stopImmediate) return;
        }
      }
    }
    let propFn = null;
    try { propFn = node['on' + type]; } catch (e) { propFn = null; }
    if (typeof propFn === 'function') {
      callHandler(node, event, propFn);
      if (event._stopImmediate) return;
    }
    // `<body onload="...">` (and `document.body.onload`) act as the window
    // load handler, like in browsers.
    if (node === global && type === 'load') {
      const body = document ? document.body : null;
      if (body && body !== global) runInlineHandlers(body, event);
    }
  }

  function dispatch(target, event) {
    if (!event || typeof event !== 'object' || typeof event.type !== 'string') {
      throw new TypeError("Failed to execute 'dispatchEvent': parameter 1 is not of type 'Event'.");
    }
    // Reset per-dispatch state so the same event object can be re-dispatched.
    event.target = null;
    event.currentTarget = null;
    event.eventPhase = 0;
    event.defaultPrevented = false;
    event._stopPropagation = false;
    event._stopImmediate = false;

    const path = buildPath(target);
    event.target = target;
    event._path = path;

    // Capture phase: window -> ... -> parent of target.
    for (let i = path.length - 1; i >= 1; i--) {
      if (event._stopPropagation || event._stopImmediate) break;
      invokeListeners(path[i], event, 1, true, false);
    }

    // Target phase: all listeners in registration order, then inline handlers.
    if (!event._stopPropagation && !event._stopImmediate) {
      invokeListeners(path[0], event, 2, false, true);
      if (!event._stopImmediate) {
        event.currentTarget = path[0];
        event.eventPhase = 2;
        runInlineHandlers(path[0], event);
      }
    }

    // Bubble phase: ancestors, then window (last), only while bubbles is true.
    if (event.bubbles) {
      for (let i = 1; i < path.length; i++) {
        if (event._stopPropagation || event._stopImmediate) break;
        invokeListeners(path[i], event, 3, false, false);
        if (event._stopImmediate) break;
        event.currentTarget = path[i];
        event.eventPhase = 3;
        runInlineHandlers(path[i], event);
      }
    }

    event.currentTarget = null;
    event.eventPhase = 0;
    return !event.defaultPrevented;
  }

  // ======================================================================
  // Style / classList / dataset
  // ======================================================================

  const UNITLESS = new Set([
    'opacity', 'z-index', 'font-weight', 'line-height', 'flex', 'flex-grow',
    'flex-shrink', 'order', 'zoom',
  ]);

  function formatCssValue(name, value) {
    if (typeof value === 'number') {
      if (!isFinite(value)) return '';
      if (UNITLESS.has(name)) return String(value);
      return value + 'px';
    }
    const s = String(value).trim();
    return s;
  }

  // Parse an inline style attribute into an ordered list of {name, value}.
  // Splits on `;` only outside quotes and parentheses.
  function parseStyleText(text) {
    const decls = [];
    const s = String(text == null ? '' : text);
    const n = s.length;
    let i = 0;
    while (i < n) {
      while (i < n && (s[i] === ';' || /\s/.test(s[i]))) i++;
      if (i >= n) break;
      let name = '';
      while (i < n && s[i] !== ':' && s[i] !== ';') {
        name += s[i];
        i++;
      }
      if (i >= n) break;
      if (s[i] === ';') { i++; continue; }
      i++; // skip ':'
      let value = '';
      let quote = '';
      let depth = 0;
      while (i < n) {
        const ch = s[i];
        if (quote) {
          value += ch;
          if (ch === '\\' && i + 1 < n) { value += s[i + 1]; i += 2; continue; }
          if (ch === quote) quote = '';
          i++;
          continue;
        }
        if (ch === '"' || ch === "'") { quote = ch; value += ch; i++; continue; }
        if (ch === '(') { depth++; value += ch; i++; continue; }
        if (ch === ')') { if (depth > 0) depth--; value += ch; i++; continue; }
        if (ch === ';' && depth === 0) { i++; break; }
        value += ch;
        i++;
      }
      name = name.trim();
      value = value.trim();
      if (!name || value === '') continue;
      if (name.indexOf('--') !== 0) name = name.toLowerCase();
      let found = -1;
      for (let k = 0; k < decls.length; k++) {
        if (decls[k].name === name) { found = k; break; }
      }
      if (found >= 0) decls[found].value = value;
      else decls.push({ name: name, value: value });
    }
    return decls;
  }

  function serializeStyle(decls) {
    const parts = [];
    for (let i = 0; i < decls.length; i++) parts.push(decls[i].name + ': ' + decls[i].value + ';');
    return parts.join(' ');
  }

  class StyleDecl {
    constructor(el) {
      Object.defineProperty(this, '_el', {
        value: el, enumerable: false, writable: false, configurable: true,
      });
    }
    _read() {
      const raw = this._el.getAttribute('style');
      return parseStyleText(raw == null ? '' : raw);
    }
    _write(decls) {
      this._el.setAttribute('style', serializeStyle(decls));
    }
    get cssText() {
      const raw = this._el.getAttribute('style');
      return raw == null ? '' : String(raw);
    }
    set cssText(v) {
      this._el.setAttribute('style', v == null ? '' : String(v));
    }
    get length() { return this._read().length; }
    item(i) {
      const decls = this._read();
      const idx = Number(i) | 0;
      return idx >= 0 && idx < decls.length ? decls[idx].name : '';
    }
    getPropertyValue(name) {
      let key = String(name).trim();
      if (key.indexOf('--') !== 0) key = key.toLowerCase();
      const decls = this._read();
      for (let i = decls.length - 1; i >= 0; i--) {
        if (decls[i].name === key) return decls[i].value;
      }
      return '';
    }
    getPropertyPriority(name) {
      const v = this.getPropertyValue(name);
      return /!\s*important\s*$/i.test(v) ? 'important' : '';
    }
    setProperty(name, value) {
      let key = String(name).trim();
      if (key.indexOf('--') !== 0) key = key.toLowerCase();
      if (key === '') return;
      if (value === null || value === undefined || value === '') {
        this.removeProperty(key);
        return;
      }
      const text = formatCssValue(key, value);
      if (text === '') {
        this.removeProperty(key);
        return;
      }
      const decls = this._read();
      let found = -1;
      for (let i = 0; i < decls.length; i++) {
        if (decls[i].name === key) { found = i; break; }
      }
      if (found >= 0) decls[found].value = text;
      else decls.push({ name: key, value: text });
      this._write(decls);
    }
    removeProperty(name) {
      let key = String(name).trim();
      if (key.indexOf('--') !== 0) key = key.toLowerCase();
      const decls = this._read();
      let old = '';
      const kept = [];
      for (let i = 0; i < decls.length; i++) {
        if (decls[i].name === key) old = decls[i].value;
        else kept.push(decls[i]);
      }
      if (kept.length !== decls.length) this._write(kept);
      return old;
    }
    toString() { return '[object CSSStyleDeclaration]'; }
    toJSON() { return this.cssText; }
  }

  function createStyle(el) {
    const target = new StyleDecl(el);
    return new Proxy(target, {
      get(t, prop) {
        if (typeof prop === 'symbol') return t[prop];
        if (prop in t) return t[prop];
        return t.getPropertyValue(camelToKebab(prop));
      },
      set(t, prop, value) {
        if (typeof prop === 'symbol') { t[prop] = value; return true; }
        if (prop in t) { t[prop] = value; return true; }
        const name = camelToKebab(prop);
        if (value === null || value === undefined) { t.removeProperty(name); return true; }
        const text = formatCssValue(name, value);
        if (text === '') t.removeProperty(name);
        else t.setProperty(name, text);
        return true;
      },
      has(t, prop) {
        if (typeof prop !== 'string') return false;
        return prop in t || t.getPropertyValue(camelToKebab(prop)) !== '';
      },
      deleteProperty(t, prop) {
        if (typeof prop === 'string' && !(prop in t)) t.removeProperty(camelToKebab(prop));
        return true;
      },
      ownKeys(t) {
        const decls = t._read();
        const keys = [];
        for (let i = 0; i < decls.length; i++) keys.push(decls[i].name);
        return keys;
      },
      getOwnPropertyDescriptor(t, prop) {
        if (typeof prop === 'string') {
          const v = t.getPropertyValue(prop);
          if (v !== '') {
            return { value: v, writable: true, enumerable: true, configurable: true };
          }
        }
        return undefined;
      },
    });
  }

  class DOMTokenList {
    constructor(el) {
      Object.defineProperty(this, '_el', {
        value: el, enumerable: false, writable: false, configurable: true,
      });
    }
    _list() {
      const raw = this._el.getAttribute('class');
      if (raw == null) return [];
      return String(raw).split(/\s+/).filter(function (t) { return t.length > 0; });
    }
    _save(tokens) {
      const seen = new Set();
      const out = [];
      for (let i = 0; i < tokens.length; i++) {
        const t = tokens[i];
        if (t && !seen.has(t)) { seen.add(t); out.push(t); }
      }
      this._el.setAttribute('class', out.join(' '));
    }
    _token(t) {
      const s = String(t);
      if (s === '') {
        throw domError('SyntaxError', "Failed to execute 'add' on 'DOMTokenList': The token provided must not be empty.");
      }
      if (/\s/.test(s)) {
        throw domError('InvalidCharacterError', "Failed to execute 'add' on 'DOMTokenList': The token provided ('" + s + "') contains HTML space characters, which are not valid in tokens.");
      }
      return s;
    }
    get length() { return this._list().length; }
    get value() {
      const raw = this._el.getAttribute('class');
      return raw == null ? '' : String(raw);
    }
    set value(v) { this._el.setAttribute('class', v == null ? '' : String(v)); }
    item(i) {
      const l = this._list();
      const idx = Number(i) | 0;
      return idx >= 0 && idx < l.length ? l[idx] : null;
    }
    contains(token) { return this._list().indexOf(String(token)) >= 0; }
    add() {
      const l = this._list();
      for (let i = 0; i < arguments.length; i++) {
        const s = this._token(arguments[i]);
        if (l.indexOf(s) < 0) l.push(s);
      }
      this._save(l);
    }
    remove() {
      const rm = [];
      for (let i = 0; i < arguments.length; i++) rm.push(this._token(arguments[i]));
      this._save(this._list().filter(function (t) { return rm.indexOf(t) < 0; }));
    }
    toggle(token, force) {
      const s = this._token(token);
      const l = this._list();
      const has = l.indexOf(s) >= 0;
      if (force === undefined) {
        if (has) { this._save(l.filter(function (t) { return t !== s; })); return false; }
        l.push(s);
        this._save(l);
        return true;
      }
      if (force) {
        if (!has) { l.push(s); this._save(l); }
        return true;
      }
      if (has) this._save(l.filter(function (t) { return t !== s; }));
      return false;
    }
    replace(token, newToken) {
      const s = this._token(token);
      const n = this._token(newToken);
      const l = this._list();
      const i = l.indexOf(s);
      if (i < 0) return false;
      l[i] = n;
      this._save(l);
      return true;
    }
    forEach(cb, thisArg) {
      const l = this._list();
      for (let i = 0; i < l.length; i++) cb.call(thisArg, l[i], i, this);
    }
    entries() { return this._list().entries(); }
    keys() { return this._list().keys(); }
    values() { return this._list().values(); }
    [Symbol.iterator]() { return this._list()[Symbol.iterator](); }
    toString() { return this.value; }
    toJSON() { return this.value; }
  }

  function createDataset(el) {
    const target = {};
    return new Proxy(target, {
      get(t, prop) {
        if (typeof prop === 'symbol') return t[prop];
        if (prop in t) return t[prop];
        const v = el.getAttribute('data-' + camelToKebab(String(prop)));
        return v == null ? undefined : v;
      },
      set(t, prop, value) {
        if (typeof prop === 'symbol') { t[prop] = value; return true; }
        el.setAttribute('data-' + camelToKebab(String(prop)), value == null ? '' : String(value));
        return true;
      },
      deleteProperty(t, prop) {
        if (typeof prop !== 'symbol') el.removeAttribute('data-' + camelToKebab(String(prop)));
        return true;
      },
      has(t, prop) {
        if (typeof prop === 'symbol') return prop in t;
        if (prop in t) return true;
        return el.getAttribute('data-' + camelToKebab(String(prop))) != null;
      },
      ownKeys() {
        const names = el.getAttributeNames();
        const out = [];
        for (let i = 0; i < names.length; i++) {
          const n = String(names[i]);
          if (n.indexOf('data-') === 0) out.push(kebabToCamel(n.slice(5)));
        }
        return out;
      },
      getOwnPropertyDescriptor(t, prop) {
        if (typeof prop === 'string') {
          const v = el.getAttribute('data-' + camelToKebab(prop));
          if (v != null) {
            return { value: v, writable: true, enumerable: true, configurable: true };
          }
        }
        return undefined;
      },
    });
  }

  const styleCache = new WeakMap();
  const classListCache = new WeakMap();
  const datasetCache = new WeakMap();

  // ======================================================================
  // DOM wrapper classes
  // ======================================================================

  const wrapCache = new Map();

  class Node extends EventTarget {
    constructor(id) {
      super();
      if (typeof id !== 'number' || !id) throw new TypeError('Illegal constructor');
      Object.defineProperty(this, '_id', {
        value: id, enumerable: false, writable: false, configurable: false,
      });
    }
    get [Symbol.toStringTag]() { return 'Node'; }
    get nodeType() { return L.nodeType(this._id); }
    get nodeName() { return L.nodeName(this._id); }
    get nodeValue() {
      const t = L.nodeType(this._id);
      if (t === 3 || t === 8) {
        const d = L.textData(this._id);
        return d == null ? '' : String(d);
      }
      return null;
    }
    set nodeValue(v) {
      const t = L.nodeType(this._id);
      if (t === 3 || t === 8) L.setTextData(this._id, v == null ? '' : String(v));
    }
    get parentNode() {
      const pid = parentIdOf(this._id);
      return pid ? __wrap(pid) : null;
    }
    get parentElement() {
      const p = this.parentNode;
      return p instanceof Element ? p : null;
    }
    get childNodes() {
      const out = [];
      let c = L.firstChild(this._id);
      let guard = 0;
      while (c && guard++ < 1000000) {
        const w = __wrap(c);
        if (w) out.push(w);
        const n = L.nextSibling(c);
        if (!n || n === c) break;
        c = n;
      }
      return out;
    }
    get children() {
      const all = this.childNodes;
      const out = [];
      for (let i = 0; i < all.length; i++) {
        if (all[i] instanceof Element) out.push(all[i]);
      }
      return out;
    }
    get firstChild() {
      const c = L.firstChild(this._id);
      return c ? __wrap(c) : null;
    }
    get lastChild() {
      const c = L.lastChild(this._id);
      return c ? __wrap(c) : null;
    }
    get firstElementChild() {
      const ch = this.children;
      return ch.length ? ch[0] : null;
    }
    get lastElementChild() {
      const ch = this.children;
      return ch.length ? ch[ch.length - 1] : null;
    }
    get nextSibling() {
      const c = L.nextSibling(this._id);
      return c ? __wrap(c) : null;
    }
    get previousSibling() {
      const c = L.previousSibling(this._id);
      return c ? __wrap(c) : null;
    }
    get nextElementSibling() {
      let c = L.nextSibling(this._id);
      let guard = 0;
      while (c && guard++ < 1000000) {
        const w = __wrap(c);
        if (w instanceof Element) return w;
        const n = L.nextSibling(c);
        if (!n || n === c) break;
        c = n;
      }
      return null;
    }
    get previousElementSibling() {
      let c = L.previousSibling(this._id);
      let guard = 0;
      while (c && guard++ < 1000000) {
        const w = __wrap(c);
        if (w instanceof Element) return w;
        const n = L.previousSibling(c);
        if (!n || n === c) break;
        c = n;
      }
      return null;
    }
    get childElementCount() { return this.children.length; }
    hasChildNodes() { return L.firstChild(this._id) !== 0; }
    get isConnected() {
      let cur = this;
      let guard = 0;
      while (cur && guard++ < 100000) {
        if (cur instanceof Document && cur._id === L.documentId) return true;
        cur = cur.parentNode;
      }
      return false;
    }
    contains(other) {
      if (other == null) return false;
      if (other === this) return true;
      let cur = other;
      let guard = 0;
      while (cur && guard++ < 100000) {
        if (cur === this) return true;
        if (typeof cur.parentNode === 'undefined') return false;
        cur = cur.parentNode;
      }
      return false;
    }
    get textContent() {
      const t = L.nodeType(this._id);
      if (t === 3 || t === 8) {
        const d = L.textData(this._id);
        return d == null ? '' : String(d);
      }
      return collectText(this._id);
    }
    set textContent(v) {
      const s = v == null ? '' : String(v);
      const t = L.nodeType(this._id);
      if (t === 3 || t === 8) {
        L.setTextData(this._id, s);
        return;
      }
      const ids = [];
      let c = L.firstChild(this._id);
      let guard = 0;
      while (c && guard++ < 1000000) {
        ids.push(c);
        const n = L.nextSibling(c);
        if (!n || n === c) break;
        c = n;
      }
      for (let i = 0; i < ids.length; i++) L.removeChild(this._id, ids[i]);
      if (s !== '') {
        const tid = L.createTextNode(s);
        if (tid) L.appendChild(this._id, tid);
      }
    }
    appendChild(child) {
      if (!(child instanceof Node)) {
        throw new TypeError("Failed to execute 'appendChild' on 'Node': parameter 1 is not of type 'Node'.");
      }
      const r = L.appendChild(this._id, child._id);
      if (!r) {
        throw domError('HierarchyRequestError', "Failed to execute 'appendChild' on 'Node': The new child element contains the parent.");
      }
      return child;
    }
    insertBefore(newNode, refNode) {
      if (!(newNode instanceof Node)) {
        throw new TypeError("Failed to execute 'insertBefore' on 'Node': parameter 1 is not of type 'Node'.");
      }
      let refId = 0;
      if (refNode !== null && refNode !== undefined) {
        if (!(refNode instanceof Node)) {
          throw new TypeError("Failed to execute 'insertBefore' on 'Node': parameter 2 is not of type 'Node'.");
        }
        if (refNode._id === newNode._id) return newNode;
        if (L.parentNode(refNode._id) !== this._id) {
          throw domError('NotFoundError', "Failed to execute 'insertBefore' on 'Node': The node before which the new node is to be inserted is not a child of this node.");
        }
        refId = refNode._id;
      }
      const r = L.insertBefore(this._id, newNode._id, refId);
      if (!r) {
        throw domError('HierarchyRequestError', "Failed to execute 'insertBefore' on 'Node': The new child element contains the parent.");
      }
      return newNode;
    }
    removeChild(child) {
      if (!(child instanceof Node)) {
        throw new TypeError("Failed to execute 'removeChild' on 'Node': parameter 1 is not of type 'Node'.");
      }
      const r = L.removeChild(this._id, child._id);
      if (!r) {
        throw domError('NotFoundError', "Failed to execute 'removeChild' on 'Node': The node to be removed is not a child of this node.");
      }
      return child;
    }
    replaceChild(newNode, oldNode) {
      if (!(newNode instanceof Node) || !(oldNode instanceof Node)) {
        throw new TypeError("Failed to execute 'replaceChild' on 'Node': parameter is not of type 'Node'.");
      }
      if (L.parentNode(oldNode._id) !== this._id) {
        throw domError('NotFoundError', "Failed to execute 'replaceChild' on 'Node': The node to be replaced is not a child of this node.");
      }
      if (newNode._id === oldNode._id) return oldNode;
      const r = L.insertBefore(this._id, newNode._id, oldNode._id);
      if (!r) {
        throw domError('HierarchyRequestError', "Failed to execute 'replaceChild' on 'Node'.");
      }
      L.removeChild(this._id, oldNode._id);
      return oldNode;
    }
    cloneNode(deep) {
      const id = L.cloneNode(this._id, !!deep);
      return id ? __wrap(id) : null;
    }
    remove() {
      const p = this.parentNode;
      if (p) p.removeChild(this);
    }
    append() {
      for (let i = 0; i < arguments.length; i++) {
        const n = arguments[i];
        if (n instanceof Node) this.appendChild(n);
        else this.appendChild(__wrap(L.createTextNode(String(n))));
      }
    }
    prepend() {
      const first = this.firstChild;
      for (let i = 0; i < arguments.length; i++) {
        const n = arguments[i];
        const node = n instanceof Node ? n : __wrap(L.createTextNode(String(n)));
        this.insertBefore(node, first);
      }
    }
  }

  class Element extends Node {
    get [Symbol.toStringTag]() { return 'HTMLElement'; }
    get tagName() { return String(L.nodeName(this._id)).toUpperCase(); }
    getAttribute(name) {
      const v = L.getAttribute(this._id, String(name));
      return v == null ? null : String(v);
    }
    setAttribute(name, value) {
      L.setAttribute(this._id, String(name), String(value));
    }
    removeAttribute(name) { L.removeAttribute(this._id, String(name)); }
    hasAttribute(name) { return L.getAttribute(this._id, String(name)) != null; }
    getAttributeNames() {
      const a = L.attributeNames(this._id);
      return a ? a.slice() : [];
    }
    get id() {
      const v = L.getAttribute(this._id, 'id');
      return v == null ? '' : String(v);
    }
    set id(v) { L.setAttribute(this._id, 'id', v == null ? '' : String(v)); }
    get className() {
      const v = L.getAttribute(this._id, 'class');
      return v == null ? '' : String(v);
    }
    set className(v) { L.setAttribute(this._id, 'class', v == null ? '' : String(v)); }
    get classList() {
      let cl = classListCache.get(this);
      if (!cl) {
        cl = new DOMTokenList(this);
        classListCache.set(this, cl);
      }
      return cl;
    }
    get style() {
      let s = styleCache.get(this);
      if (!s) {
        s = createStyle(this);
        styleCache.set(this, s);
      }
      return s;
    }
    get dataset() {
      let d = datasetCache.get(this);
      if (!d) {
        d = createDataset(this);
        datasetCache.set(this, d);
      }
      return d;
    }
    get hidden() { return L.getAttribute(this._id, 'hidden') != null; }
    set hidden(v) {
      if (v) L.setAttribute(this._id, 'hidden', '');
      else L.removeAttribute(this._id, 'hidden');
    }
    get innerHTML() {
      const s = L.innerHTML(this._id);
      return s == null ? '' : String(s);
    }
    set innerHTML(v) { L.setInnerHTML(this._id, v == null ? '' : String(v)); }
    get outerHTML() {
      const s = L.outerHTML(this._id);
      return s == null ? '' : String(s);
    }
    set outerHTML(v) { /* not supported in M3 */ }
  }

  class HTMLElement extends Element {}

  class Text extends Node {
    get [Symbol.toStringTag]() { return 'Text'; }
    get data() {
      const d = L.textData(this._id);
      return d == null ? '' : String(d);
    }
    set data(v) { L.setTextData(this._id, v == null ? '' : String(v)); }
    get length() { return this.data.length; }
  }

  class Comment extends Node {
    get [Symbol.toStringTag]() { return 'Comment'; }
    get data() {
      const d = L.textData(this._id);
      return d == null ? '' : String(d);
    }
    set data(v) { L.setTextData(this._id, v == null ? '' : String(v)); }
    get length() { return this.data.length; }
  }

  let readyState = 'loading';

  class Document extends Node {
    get [Symbol.toStringTag]() { return 'HTMLDocument'; }
    get documentElement() {
      const ch = this.children;
      return ch.length ? ch[0] : null;
    }
    _findChildElement(tag) {
      const root = this.documentElement;
      if (!root) return null;
      const ch = root.children;
      for (let i = 0; i < ch.length; i++) {
        if (String(ch[i].nodeName).toLowerCase() === tag) return ch[i];
      }
      return null;
    }
    get head() { return this._findChildElement('head'); }
    get body() {
      const root = this.documentElement;
      if (!root) return null;
      const ch = root.children;
      for (let i = 0; i < ch.length; i++) {
        const n = String(ch[i].nodeName).toLowerCase();
        if (n === 'body' || n === 'frameset') return ch[i];
      }
      return null;
    }
    _findTitleElement() {
      const ids = [];
      walkElements(this._id, ids);
      for (let i = 0; i < ids.length; i++) {
        if (String(L.nodeName(ids[i])).toLowerCase() === 'title') return __wrap(ids[i]);
      }
      return null;
    }
    get title() {
      const el = this._findTitleElement();
      if (!el) return '';
      return String(el.textContent || '').replace(/\s+/g, ' ').trim();
    }
    set title(v) {
      const text = v == null ? '' : String(v);
      let el = this._findTitleElement();
      if (!el) {
        const root = this.documentElement;
        if (!root) return;
        let head = this.head;
        if (!head) {
          const hid = L.createElement('head');
          if (!hid) return;
          L.appendChild(root._id, hid);
          head = __wrap(hid);
        }
        const tid = L.createElement('title');
        if (!tid) return;
        L.appendChild(head._id, tid);
        el = __wrap(tid);
      }
      el.textContent = text;
    }
    get URL() { return L.docURL || 'about:blank'; }
    get documentURI() { return this.URL; }
    get baseURI() { return L.baseURL || L.docURL || 'about:blank'; }
    get readyState() { return readyState; }
    set readyState(v) { readyState = String(v); }
    get currentScript() { return null; }
    set currentScript(v) { /* no-op */ }
    get defaultView() { return global; }
    get location() { return global.location; }
    set location(v) { /* no navigation */ }
    createElement(tag) {
      const name = String(tag);
      const id = L.createElement(name);
      if (!id) {
        throw domError('InvalidCharacterError', "Failed to execute 'createElement' on 'Document': The tag name provided ('" + name + "') is not a valid name.");
      }
      return __wrap(id);
    }
    createTextNode(text) {
      const id = L.createTextNode(text == null ? '' : String(text));
      return id ? __wrap(id) : null;
    }
    createComment(data) {
      const id = L.createComment(data == null ? '' : String(data));
      return id ? __wrap(id) : null;
    }
    getElementById(id) {
      const want = String(id);
      if (want === '') return null;
      const ids = [];
      walkElements(this._id, ids);
      for (let i = 0; i < ids.length; i++) {
        const v = L.getAttribute(ids[i], 'id');
        if (v != null && String(v) === want) return __wrap(ids[i]);
      }
      return null;
    }
  }

  function __wrap(id) {
    if (!id) return null;
    const cached = wrapCache.get(id);
    if (cached) return cached;
    const t = L.nodeType(id);
    let w = null;
    if (t === 1) w = new HTMLElement(id);
    else if (t === 3) w = new Text(id);
    else if (t === 8) w = new Comment(id);
    else if (t === 9) w = new Document(id);
    else return null;
    wrapCache.set(id, w);
    return w;
  }

  // Shared query / collection methods for Element and Document.
  function addQueryMethods(proto) {
    proto.querySelector = function (sel) {
      const id = L.querySelector(this._id, String(sel));
      return id ? __wrap(id) : null;
    };
    proto.querySelectorAll = function (sel) {
      const ids = L.querySelectorAll(this._id, String(sel)) || [];
      const out = [];
      for (let i = 0; i < ids.length; i++) {
        const w = __wrap(ids[i]);
        if (w) out.push(w);
      }
      return out;
    };
    proto.getElementsByTagName = function (tag) {
      const want = String(tag).toLowerCase();
      const ids = [];
      walkElements(this._id, ids);
      const out = [];
      for (let i = 0; i < ids.length; i++) {
        if (want === '*' || String(L.nodeName(ids[i])).toLowerCase() === want) {
          const w = __wrap(ids[i]);
          if (w) out.push(w);
        }
      }
      return out;
    };
    proto.getElementsByClassName = function (names) {
      const tokens = String(names).split(/\s+/).filter(function (t) { return t.length > 0; });
      if (tokens.length === 0) return [];
      const ids = [];
      walkElements(this._id, ids);
      const out = [];
      for (let i = 0; i < ids.length; i++) {
        const cls = L.getAttribute(ids[i], 'class');
        if (cls == null) continue;
        const list = String(cls).split(/\s+/);
        let ok = true;
        for (let k = 0; k < tokens.length; k++) {
          if (list.indexOf(tokens[k]) < 0) { ok = false; break; }
        }
        if (ok) {
          const w = __wrap(ids[i]);
          if (w) out.push(w);
        }
      }
      return out;
    };
  }

  addQueryMethods(Element.prototype);
  addQueryMethods(Document.prototype);

  Element.prototype.matches = function (sel) {
    return !!L.matches(this._id, String(sel));
  };
  Element.prototype.closest = function (sel) {
    const id = L.closest(this._id, String(sel));
    return id ? __wrap(id) : null;
  };
  Element.prototype.getBoundingClientRect = function () {
    return { x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 };
  };

  // ======================================================================
  // console
  // ======================================================================

  function formatConsoleArg(v) {
    if (typeof v === 'string') return v;
    if (v === undefined) return 'undefined';
    if (v === null) return 'null';
    if (typeof v === 'number' || typeof v === 'boolean') return String(v);
    try {
      const s = JSON.stringify(v);
      if (s !== undefined) return s;
    } catch (e) { /* fall through to String */ }
    try { return String(v); } catch (e) { return '[object Object]'; }
  }

  function consoleWrite(level, args) {
    const parts = [];
    for (let i = 0; i < args.length; i++) parts.push(formatConsoleArg(args[i]));
    L.log(level, parts.join(' '));
  }

  const consoleObj = {
    log() { consoleWrite('log', arguments); },
    info() { consoleWrite('info', arguments); },
    warn() { consoleWrite('warn', arguments); },
    error() { consoleWrite('error', arguments); },
    debug() { consoleWrite('debug', arguments); },
  };

  // ======================================================================
  // Timers (virtual clock)
  // ======================================================================

  let clock = 0;
  let nextTimerId = 1;
  const timers = new Map();

  function toDelay(delay) {
    let d = Number(delay);
    if (!isFinite(d) || d < 0) d = 0;
    return d;
  }

  function schedule(fn, delay, args, repeat) {
    if (typeof fn !== 'function') return 0;
    const d = toDelay(delay);
    const id = nextTimerId++;
    timers.set(id, {
      id: id,
      due: clock + d,
      interval: repeat ? d : 0,
      fn: fn,
      args: args,
      cancelled: false,
    });
    return id;
  }

  function clearTimer(id) {
    const key = Number(id);
    const t = timers.get(key);
    if (t) {
      t.cancelled = true;
      timers.delete(key);
    }
  }

  function setTimeout(fn, delay) {
    const args = [];
    for (let i = 2; i < arguments.length; i++) args.push(arguments[i]);
    return schedule(fn, delay, args, false);
  }

  function setInterval(fn, delay) {
    const args = [];
    for (let i = 2; i < arguments.length; i++) args.push(arguments[i]);
    return schedule(fn, delay, args, true);
  }

  function clearTimeout(id) { clearTimer(id); }
  function clearInterval(id) { clearTimer(id); }

  function drainTimers() {
    let count = 0;
    while (count < 256) {
      let best = null;
      for (const t of timers.values()) {
        if (t.cancelled) continue;
        if (t.due > 1000) continue;
        if (best === null || t.due < best.due || (t.due === best.due && t.id < best.id)) best = t;
      }
      if (best === null) break;
      clock = best.due;
      if (best.interval > 0) {
        best.due = best.due + best.interval;
      } else {
        timers.delete(best.id);
      }
      count++;
      try {
        best.fn.apply(global, best.args);
      } catch (e) {
        reportError('Error in timer callback: ', e);
      }
    }
    return count;
  }

  function requestAnimationFrame(fn) {
    if (typeof fn !== 'function') return 0;
    return setTimeout(function () { fn(Date.now()); }, 16);
  }

  function cancelAnimationFrame(id) { clearTimeout(id); }

  function queueMicrotask(fn) {
    if (typeof fn !== 'function') {
      throw new TypeError("Failed to execute 'queueMicrotask': parameter 1 is not of type 'Function'.");
    }
    Promise.resolve().then(function () {
      try { fn(); } catch (e) { reportError('Error in microtask: ', e); }
    });
  }

  // ======================================================================
  // Storage
  // ======================================================================

  function makeStorage(kind) {
    const api = {
      getItem(key) {
        const v = L.storageGet(kind, String(key));
        return v == null ? null : String(v);
      },
      setItem(key, value) {
        L.storageSet(kind, String(key), String(value));
      },
      removeItem(key) {
        L.storageRemove(kind, String(key));
      },
      clear() {
        const keys = L.storageKeys(kind) || [];
        for (let i = 0; i < keys.length; i++) L.storageRemove(kind, String(keys[i]));
      },
      key(index) {
        const keys = L.storageKeys(kind) || [];
        const i = Number(index);
        if (!isFinite(i) || i < 0) return null;
        const k = keys[Math.floor(i)];
        return k === undefined || k === null ? null : String(k);
      },
    };
    Object.defineProperty(api, 'length', {
      get() { return (L.storageKeys(kind) || []).length; },
      enumerable: true,
      configurable: true,
    });
    return api;
  }

  // ======================================================================
  // fetch
  // ======================================================================

  const STATUS_TEXT = {
    200: 'OK', 201: 'Created', 202: 'Accepted', 204: 'No Content',
    301: 'Moved Permanently', 302: 'Found', 303: 'See Other', 304: 'Not Modified',
    307: 'Temporary Redirect', 308: 'Permanent Redirect',
    400: 'Bad Request', 401: 'Unauthorized', 403: 'Forbidden', 404: 'Not Found',
    405: 'Method Not Allowed', 408: 'Request Timeout', 409: 'Conflict',
    410: 'Gone', 418: "I'm a teapot", 429: 'Too Many Requests',
    500: 'Internal Server Error', 501: 'Not Implemented', 502: 'Bad Gateway',
    503: 'Service Unavailable', 504: 'Gateway Timeout',
  };

  function makeResponse(status, url, body) {
    const headers = {
      get(name) { return null; },
      has(name) { return false; },
      forEach() {},
      entries() { return [][Symbol.iterator](); },
      keys() { return [][Symbol.iterator](); },
      values() { return [][Symbol.iterator](); },
    };
    const resp = {
      ok: status >= 200 && status <= 299,
      status: status,
      statusText: STATUS_TEXT[status] || '',
      url: url,
      type: 'basic',
      redirected: false,
      headers: headers,
      bodyUsed: false,
      text() { return Promise.resolve(body); },
      json() {
        return new Promise(function (resolve, reject) {
          let parsed;
          try { parsed = JSON.parse(body); } catch (e) { reject(e); return; }
          resolve(parsed);
        });
      },
      clone() { return makeResponse(status, url, body); },
    };
    return resp;
  }

  function fetch(input, init) {
    const opts = (init && typeof init === 'object') ? init : {};
    const url = String(input);
    let method = opts.method === undefined || opts.method === null ? 'GET' : String(opts.method);
    method = method.toUpperCase();
    let body = null;
    if (opts.body !== undefined && opts.body !== null) body = String(opts.body);
    return new Promise(function (resolve, reject) {
      let raw;
      try {
        raw = L.fetch(method, url, body);
      } catch (e) {
        reject(new TypeError(String((e && e.message) || e)));
        return;
      }
      let res;
      try {
        res = JSON.parse(String(raw));
      } catch (e) {
        reject(new TypeError('Invalid response from fetch'));
        return;
      }
      if (!res || typeof res !== 'object') {
        reject(new TypeError('Invalid response from fetch'));
        return;
      }
      const err = res.error == null ? '' : String(res.error);
      if (err !== '') {
        reject(new TypeError(err));
        return;
      }
      const status = Number(res.status) || 0;
      const respUrl = res.url == null ? '' : String(res.url);
      const respBody = res.body == null ? '' : String(res.body);
      resolve(makeResponse(status, respUrl, respBody));
    });
  }

  // ======================================================================
  // Base64 (Latin-1)
  // ======================================================================

  const B64_CHARS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

  function btoa(data) {
    const s = String(data);
    let out = '';
    for (let i = 0; i < s.length; i += 3) {
      const c1 = s.charCodeAt(i);
      const has2 = i + 1 < s.length;
      const has3 = i + 2 < s.length;
      const c2 = has2 ? s.charCodeAt(i + 1) : 0;
      const c3 = has3 ? s.charCodeAt(i + 2) : 0;
      if (c1 > 255 || c2 > 255 || c3 > 255) {
        throw domError('InvalidCharacterError', "Failed to execute 'btoa' on 'Window': The string to be encoded contains characters outside of the Latin1 range.");
      }
      const n = (c1 << 16) | (c2 << 8) | c3;
      out += B64_CHARS[(n >> 18) & 63] + B64_CHARS[(n >> 12) & 63];
      out += has2 ? B64_CHARS[(n >> 6) & 63] : '=';
      out += has3 ? B64_CHARS[n & 63] : '=';
    }
    return out;
  }

  function atob(data) {
    let s = String(data).replace(/[\t\n\f\r ]/g, '');
    if (s.length % 4 === 0) s = s.replace(/={1,2}$/, '');
    if (s.length % 4 === 1) {
      throw domError('InvalidCharacterError', "Failed to execute 'atob' on 'Window': The string to be decoded is not correctly encoded.");
    }
    let out = '';
    let buffer = 0;
    let bits = 0;
    for (let i = 0; i < s.length; i++) {
      const v = B64_CHARS.indexOf(s[i]);
      if (v < 0) {
        throw domError('InvalidCharacterError', "Failed to execute 'atob' on 'Window': The string to be decoded is not correctly encoded.");
      }
      buffer = (buffer << 6) | v;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out += String.fromCharCode((buffer >> bits) & 255);
      }
    }
    return out;
  }

  // ======================================================================
  // Environment objects
  // ======================================================================

  const locationObj = {
    get href() { return L.locationHref || 'about:blank'; },
    set href(v) { /* no navigation */ },
    get protocol() { return L.locationProtocol || ''; },
    get host() { return L.locationHost || ''; },
    get hostname() { return L.locationHostname || ''; },
    get port() { return L.locationPort || ''; },
    get pathname() { return L.locationPathname || ''; },
    get search() { return L.locationSearch || ''; },
    get hash() { return L.locationHash || ''; },
    get origin() { return L.locationOrigin || ''; },
    assign(url) { /* no navigation */ },
    replace(url) { /* no navigation */ },
    reload() { /* no navigation */ },
    toString() { return this.href; },
  };

  const navigatorObj = {
    userAgent: L.userAgent || '',
    language: 'en-US',
    languages: ['en-US'],
    platform: 'Win32',
    onLine: true,
    cookieEnabled: true,
    appName: 'Netscape',
    appVersion: L.userAgent || '',
    vendor: '',
    hardwareConcurrency: 1,
  };

  const localStorageObj = makeStorage('local');
  const sessionStorageObj = makeStorage('session');

  function alert(msg) {
    L.dialog('alert', String(msg));
  }

  function confirm(msg) {
    L.dialog('confirm', String(msg));
    return false;
  }

  function prompt(msg, def) {
    L.dialog('prompt', String(msg));
    return null;
  }

  function getComputedStyle(el, pseudoElt) {
    if (!el || !(el instanceof Element)) {
      throw new TypeError("Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'.");
    }
    return {
      getPropertyValue(name) { return el.style.getPropertyValue(name); },
      getPropertyPriority(name) { return ''; },
    };
  }

  // ======================================================================
  // document + globals
  // ======================================================================

  const document = __wrap(L.documentId);

  global.window = global;
  global.self = global;
  global.top = global;
  global.parent = global;

  global.document = document;
  global.location = locationObj;
  global.navigator = navigatorObj;
  global.console = consoleObj;
  global.localStorage = localStorageObj;
  global.sessionStorage = sessionStorageObj;

  global.setTimeout = setTimeout;
  global.clearTimeout = clearTimeout;
  global.setInterval = setInterval;
  global.clearInterval = clearInterval;
  global.queueMicrotask = queueMicrotask;
  global.requestAnimationFrame = requestAnimationFrame;
  global.cancelAnimationFrame = cancelAnimationFrame;

  global.fetch = fetch;
  global.alert = alert;
  global.confirm = confirm;
  global.prompt = prompt;
  global.atob = atob;
  global.btoa = btoa;

  global.Event = Event;
  global.CustomEvent = CustomEvent;
  global.EventTarget = EventTarget;
  global.Node = Node;
  global.Element = Element;
  global.HTMLElement = HTMLElement;
  global.Text = Text;
  global.Comment = Comment;
  global.Document = Document;

  global.getComputedStyle = getComputedStyle;
  global.__wrap = __wrap;

  // Window event methods (the window is the global object itself).
  global.addEventListener = function (type, listener, options) {
    addListener(global, type, listener, options);
  };
  global.removeEventListener = function (type, listener, options) {
    removeListener(global, type, listener, options);
  };
  global.dispatchEvent = function (event) {
    return dispatch(global, event);
  };

  // Called by the Rust side after all scripts ran: DOMContentLoaded on the
  // document, load on the window, then drain the virtual-clock timers.
  L.fireLoad = function () {
    clock = 0;
    readyState = 'interactive';
    dispatch(document, new Event('DOMContentLoaded', { bubbles: true, cancelable: false }));
    readyState = 'complete';
    dispatch(global, new Event('load', { bubbles: false, cancelable: false }));
    return drainTimers();
  };
})(typeof globalThis !== 'undefined' ? globalThis : this);
