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

  class MouseEvent extends Event {
    constructor(type, init) {
      if (init === null || init === undefined) init = {};
      super(type, init);
      this.view = global;
      this.clientX = Number(init.clientX) || 0;
      this.clientY = Number(init.clientY) || 0;
      this.screenX = this.clientX;
      this.screenY = this.clientY;
      this.button = init.button | 0;
      this.buttons = init.buttons | 0;
      this.relatedTarget = null;
    }
  }

  class KeyboardEvent extends Event {
    constructor(type, init) {
      if (init === null || init === undefined) init = {};
      super(type, init);
      this.view = global;
      this.key = init.key !== undefined ? String(init.key) : '';
      this.code = init.code !== undefined ? String(init.code) : '';
      this.location = 0;
      this.ctrlKey = !!init.ctrlKey;
      this.shiftKey = !!init.shiftKey;
      this.altKey = !!init.altKey;
      this.metaKey = !!init.metaKey;
      this.repeat = !!init.repeat;
      this.getModifierState = function (name) {
        if (name === 'Control') return this.ctrlKey;
        if (name === 'Shift') return this.shiftKey;
        if (name === 'Alt') return this.altKey;
        if (name === 'Meta') return this.metaKey;
        return false;
      };
      const k = this.key;
      this.keyCode = k.length === 1 ? k.charCodeAt(0) : 0;
      this.which = this.keyCode;
    }
  }

  class InputEvent extends Event {
    constructor(type, init) {
      if (init === null || init === undefined) init = {};
      super(type, init);
      this.data = (init.data !== undefined && init.data !== null) ? String(init.data) : null;
      this.inputType = init.inputType !== undefined ? String(init.inputType) : '';
      this.isComposing = !!init.isComposing;
    }
  }

  class FocusEvent extends Event {
    constructor(type, init) {
      if (init === null || init === undefined) init = {};
      super(type, init);
      this.relatedTarget = init.relatedTarget || null;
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

  // ======================================================================
  // M4: form controls, focus, URL helpers
  // ======================================================================

  // Per-node control state (`value`, `checked`, `selectedIndex`...). Live
  // runtimes persist it in the native state map (survives re-renders, feeds
  // `View::has_unsaved_input`); mock/one-shot runtimes fall back to memory.
  const controlState = (() => {
    if (typeof L.getState === 'function' && typeof L.setState === 'function' && typeof L.clearState === 'function') {
      return {
        get(id, key) { return L.getState(id, key); },
        set(id, key, v) { L.setState(id, key, String(v)); },
        clear(id, key) { L.clearState(id, key); },
      };
    }
    const mem = new Map();
    return {
      get(id, key) {
        const e = mem.get(id);
        return e && e.has(key) ? e.get(key) : undefined;
      },
      set(id, key, v) {
        let e = mem.get(id);
        if (!e) { e = new Map(); mem.set(id, e); }
        e.set(key, String(v));
      },
      clear(id, key) {
        const e = mem.get(id);
        if (e) e.delete(key);
      },
    };
  })();

  function nodeTag(id) { return String(L.nodeName(id)).toLowerCase(); }

  function controlValue(el) {
    const st = controlState.get(el._id, 'value');
    if (st !== undefined && st !== null) return String(st);
    const tag = nodeTag(el._id);
    if (tag === 'input') {
      const t = L.getAttribute(el._id, 'type') || 'text';
      const lower = String(t).toLowerCase();
      if (lower === 'checkbox' || lower === 'radio') {
        const v = L.getAttribute(el._id, 'value');
        return v == null ? 'on' : String(v);
      }
      const v = L.getAttribute(el._id, 'value');
      return v == null ? '' : String(v);
    }
    if (tag === 'textarea') return el.textContent || '';
    if (tag === 'button') {
      const v = L.getAttribute(el._id, 'value');
      if (v != null) return String(v);
    }
    if (tag === 'option') {
      const v = L.getAttribute(el._id, 'value');
      if (v != null) return String(v);
    }
    return '';
  }

  function dispatchInput(el, data, inputType) {
    dispatch(el, new InputEvent('input', {
      bubbles: true,
      cancelable: false,
      data: data !== undefined ? data : null,
      inputType: inputType || 'insertText',
    }));
  }

  function dispatchChange(el) {
    dispatch(el, new Event('change', { bubbles: true, cancelable: false }));
  }

  const INPUT_TYPES = [
    'text', 'button', 'checkbox', 'radio', 'submit', 'reset', 'image', 'file',
    'hidden', 'range', 'color', 'date', 'datetime-local', 'email', 'month',
    'number', 'password', 'search', 'tel', 'time', 'url', 'week',
  ];

  class HTMLInputElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLInputElement'; }
    get type() {
      const v = L.getAttribute(this._id, 'type');
      return v == null ? 'text' : String(v).toLowerCase();
    }
    set type(v) {
      const t = String(v == null ? '' : v).toLowerCase();
      const cur = this.type;
      if (INPUT_TYPES.indexOf(t) < 0) return;
      this.setAttribute('type', t);
      // Switching to/from checkbox/radio drops the value state (browser rule).
      const curBool = cur === 'checkbox' || cur === 'radio';
      const newBool = t === 'checkbox' || t === 'radio';
      if (curBool !== newBool) controlState.clear(this._id, 'value');
      resetSelectionState(this._id);
    }
    get name() {
      const v = L.getAttribute(this._id, 'name');
      return v == null ? '' : String(v);
    }
    set name(v) { this.setAttribute('name', String(v == null ? '' : v)); }
    get value() { return controlValue(this); }
    set value(v) {
      const s = String(v == null ? '' : v);
      if (this.value !== s) controlState.set(this._id, 'value', s);
      resetSelectionState(this._id);
    }
    get checked() {
      if (this.type !== 'checkbox' && this.type !== 'radio') return false;
      const st = controlState.get(this._id, 'checked');
      if (st !== undefined && st !== null) return st === 'true';
      return L.getAttribute(this._id, 'checked') != null;
    }
    set checked(v) {
      if (this.type !== 'checkbox' && this.type !== 'radio') return;
      if (v) {
        controlState.set(this._id, 'checked', 'true');
        const name = this.name;
        if (this.type === 'radio' && name !== '') uncheckRadios(name, this._id);
      } else {
        controlState.set(this._id, 'checked', 'false');
      }
    }
    get disabled() { return L.getAttribute(this._id, 'disabled') != null; }
    set disabled(v) {
      if (v) this.setAttribute('disabled', '');
      else this.removeAttribute('disabled');
    }
    get readOnly() { return L.getAttribute(this._id, 'readonly') != null; }
    set readOnly(v) {
      if (v) this.setAttribute('readonly', '');
      else this.removeAttribute('readonly');
    }
    get form() {
      const fid = L.closest(this._id, 'form');
      return fid ? __wrap(fid) : null;
    }
    get labels() { return []; }
    get files() { return []; }
    get autocomplete() {
      const v = L.getAttribute(this._id, 'autocomplete');
      return v == null ? '' : String(v);
    }
    set autocomplete(v) { this.setAttribute('autocomplete', String(v == null ? '' : v)); }
    get selectionStart() { return getSelectionStartOf(this._id); }
    set selectionStart(v) { setSelectionStartOf(this._id, v); }
    get selectionEnd() { return getSelectionEndOf(this._id); }
    set selectionEnd(v) { setSelectionEndOf(this._id, v); }
    select() { selectAllTextOf(this._id); }
    setSelectionRange(start, end, direction) { setSelectionRangeOf(this._id, start, end, direction); }
    setRangeText(replacement, start, end, selectionMode) { setRangeTextOf(this._id, arguments); }
  }

  function uncheckRadios(name, exceptId) {
    const ids = [];
    walkElements(L.documentId, ids);
    for (let i = 0; i < ids.length; i++) {
      if (ids[i] === exceptId) continue;
      if (nodeTag(ids[i]) !== 'input') continue;
      if (L.getAttribute(ids[i], 'type') == null) continue;
      const t = String(L.getAttribute(ids[i], 'type')).toLowerCase();
      if (t !== 'radio') continue;
      const n = L.getAttribute(ids[i], 'name');
      if (n == null || String(n) !== name) continue;
      controlState.set(ids[i], 'checked', 'false');
    }
  }

  class HTMLTextAreaElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLTextAreaElement'; }
    get name() {
      const v = L.getAttribute(this._id, 'name');
      return v == null ? '' : String(v);
    }
    set name(v) { this.setAttribute('name', String(v == null ? '' : v)); }
    get value() { return controlValue(this); }
    set value(v) {
      const s = String(v == null ? '' : v);
      if (this.value !== s) controlState.set(this._id, 'value', s);
      resetSelectionState(this._id);
    }
    get rows() {
      const v = L.getAttribute(this._id, 'rows');
      const n = v == null ? 0 : parseInt(v, 10);
      return isNaN(n) ? 2 : n;
    }
    get cols() {
      const v = L.getAttribute(this._id, 'cols');
      const n = v == null ? 0 : parseInt(v, 10);
      return isNaN(n) ? 20 : n;
    }
    get form() {
      const fid = L.closest(this._id, 'form');
      return fid ? __wrap(fid) : null;
    }
    get selectionStart() { return getSelectionStartOf(this._id); }
    set selectionStart(v) { setSelectionStartOf(this._id, v); }
    get selectionEnd() { return getSelectionEndOf(this._id); }
    set selectionEnd(v) { setSelectionEndOf(this._id, v); }
    select() { selectAllTextOf(this._id); }
    setSelectionRange(start, end, direction) { setSelectionRangeOf(this._id, start, end, direction); }
    setRangeText(replacement, start, end, selectionMode) { setRangeTextOf(this._id, arguments); }
  }

  class HTMLOptionElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLOptionElement'; }
    get value() {
      const v = L.getAttribute(this._id, 'value');
      if (v != null) return String(v);
      return this.textContent || '';
    }
    set value(v) { this.setAttribute('value', String(v == null ? '' : v)); }
    get selected() { return L.getAttribute(this._id, 'selected') != null; }
    set selected(v) {
      if (v) this.setAttribute('selected', '');
      else this.removeAttribute('selected');
      const sel = L.parentNode(this._id);
      if (sel && nodeTag(sel) === 'select' && !L.getAttribute(sel, 'multiple')) {
        const ids = [];
        walkElements(sel, ids);
        for (let i = 0; i < ids.length; i++) {
          if (ids[i] !== this._id) L.removeAttribute(ids[i], 'selected');
        }
      }
    }
    get label() {
      const v = L.getAttribute(this._id, 'label');
      if (v != null) return String(v);
      return this.textContent || '';
    }
    get disabled() { return L.getAttribute(this._id, 'disabled') != null; }
    set disabled(v) {
      if (v) this.setAttribute('disabled', '');
      else this.removeAttribute('disabled');
    }
    get index() {
      const sel = L.parentNode(this._id);
      if (!sel || nodeTag(sel) !== 'select') return -1;
      const c = L.firstChild(sel);
      let i = 0;
      let cur = c;
      while (cur) {
        if (nodeTag(cur) === 'option') {
          if (cur === this._id) return i;
          i++;
        }
        cur = L.nextSibling(cur);
      }
      return -1;
    }
  }

  function selectOptions(selId) {
    const ids = [];
    walkElements(selId, ids);
    const out = [];
    for (let i = 0; i < ids.length; i++) {
      if (nodeTag(ids[i]) === 'option') out.push(__wrap(ids[i]));
    }
    return out;
  }

  class HTMLSelectElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLSelectElement'; }
    get name() {
      const v = L.getAttribute(this._id, 'name');
      return v == null ? '' : String(v);
    }
    set name(v) { this.setAttribute('name', String(v == null ? '' : v)); }
    get multiple() { return L.getAttribute(this._id, 'multiple') != null; }
    set multiple(v) {
      if (v) this.setAttribute('multiple', '');
      else this.removeAttribute('multiple');
    }
    get size() {
      const v = L.getAttribute(this._id, 'size');
      const n = v == null ? 0 : parseInt(v, 10);
      return isNaN(n) ? 1 : n;
    }
    get options() { return selectOptions(this._id); }
    get length() { return this.options.length; }
    get selectedIndex() {
      const st = controlState.get(this._id, 'selectedIndex');
      if (st !== undefined && st !== null && st !== '') return parseInt(st, 10);
      const opts = this.options;
      for (let i = 0; i < opts.length; i++) {
        if (opts[i].selected) return i;
      }
      return opts.length ? 0 : -1;
    }
    set selectedIndex(v) {
      const i = parseInt(v, 10);
      const opts = this.options;
      if (isNaN(i) || i < 0 || i >= opts.length) return;
      for (let k = 0; k < opts.length; k++) opts[k].selected = (k === i);
      controlState.set(this._id, 'selectedIndex', String(i));
    }
    get value() {
      const opts = this.options;
      if (!opts.length) return '';
      let sel = this.selectedIndex;
      if (sel < 0) sel = 0;
      return opts[sel] ? opts[sel].value : '';
    }
    set value(v) {
      const s = String(v == null ? '' : v);
      const opts = this.options;
      let found = false;
      for (let i = 0; i < opts.length; i++) {
        const match = opts[i].value === s;
        if (match) found = true;
        opts[i].selected = this.multiple ? match : (match && found);
        if (!this.multiple && found) break;
      }
      if (!found) {
        for (let i = 0; i < opts.length; i++) opts[i].selected = false;
      }
    }
    add(option, index) {
      const target = option instanceof HTMLOptionElement ? option : null;
      if (!target) return;
      if (index == null || index >= this.length) this.appendChild(target);
      else {
        const opts = this.options;
        if (index < 0) return;
        if (opts[index]) this.insertBefore(target, opts[index]);
        else this.appendChild(target);
      }
    }
    remove(index) {
      const opts = this.options;
      const i = parseInt(index, 10);
      if (isNaN(i) || i < 0 || i >= opts.length) return;
      const o = opts[i];
      const p = o.parentNode;
      if (p) p.removeChild(o);
    }
    get form() {
      const fid = L.closest(this._id, 'form');
      return fid ? __wrap(fid) : null;
    }
  }

  class HTMLButtonElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLButtonElement'; }
    get value() {
      const v = L.getAttribute(this._id, 'value');
      if (v != null) return String(v);
      return (this.textContent || '').trim();
    }
    set value(v) { this.setAttribute('value', String(v == null ? '' : v)); }
    get type() {
      const v = L.getAttribute(this._id, 'type');
      if (v == null) return 'submit';
      const t = String(v).toLowerCase();
      return t === 'submit' || t === 'reset' || t === 'button' ? t : 'submit';
    }
    set type(v) {
      const t = String(v == null ? '' : v).toLowerCase();
      if (t === 'submit' || t === 'reset' || t === 'button') this.setAttribute('type', t);
    }
    get name() {
      const v = L.getAttribute(this._id, 'name');
      return v == null ? '' : String(v);
    }
    set name(v) { this.setAttribute('name', String(v == null ? '' : v)); }
    get disabled() { return L.getAttribute(this._id, 'disabled') != null; }
    set disabled(v) {
      if (v) this.setAttribute('disabled', '');
      else this.removeAttribute('disabled');
    }
    get form() {
      const fid = L.closest(this._id, 'form');
      return fid ? __wrap(fid) : null;
    }
    get formAlign() { return ''; }
  }

  class HTMLFormElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLFormElement'; }
    get action() {
      const v = L.getAttribute(this._id, 'action');
      if (v == null || String(v).trim() === '') return currentLocationHref();
      return resolveURLRef(String(v), currentLocationHref());
    }
    set action(v) { this.setAttribute('action', String(v == null ? '' : v)); }
    get method() {
      const v = L.getAttribute(this._id, 'method');
      return v == null ? 'get' : String(v).toLowerCase();
    }
    set method(v) {
      const m = String(v == null ? '' : v).toLowerCase();
      if (m === 'get' || m === 'post') this.setAttribute('method', m);
    }
    get enctype() {
      const v = L.getAttribute(this._id, 'enctype');
      if (v == null) return 'application/x-www-form-urlencoded';
      return String(v);
    }
    set enctype(v) { this.setAttribute('enctype', String(v == null ? '' : v)); }
    get encoding() { return this.enctype; }
    get elements() {
      const ids = [];
      walkElements(this._id, ids);
      const out = [];
      for (let i = 0; i < ids.length; i++) {
        const t = nodeTag(ids[i]);
        if (t === 'input' || t === 'textarea' || t === 'select' || t === 'button') {
          out.push(__wrap(ids[i]));
        }
      }
      return out;
    }
    get length() { return this.elements.length; }
    item(index) {
      const n = parseInt(index, 10);
      if (isNaN(n) || n < 0) return null;
      const els = this.elements;
      return n < els.length ? els[n] : null;
    }
    namedItem(name) {
      const want = String(name);
      const els = this.elements;
      for (let i = 0; i < els.length; i++) {
        if (els[i].name !== undefined && String(els[i].name) === want) return els[i];
      }
      return null;
    }
    submit(submitter) {
      const ev = new Event('submit', { bubbles: true, cancelable: true });
      dispatch(this, ev);
      if (!ev.defaultPrevented) defaultSubmit(this, submitter);
    }
    requestSubmit(submitter) { this.submit(submitter); }
    reset() {
      const ev = new Event('reset', { bubbles: true, cancelable: true });
      dispatch(this, ev);
      if (ev.defaultPrevented) return;
      const els = this.elements;
      for (let i = 0; i < els.length; i++) {
        const el = els[i];
        controlState.clear(el._id, 'value');
        controlState.clear(el._id, 'checked');
        controlState.clear(el._id, 'selectedIndex');
        resetSelectionState(el._id);
      }
    }
  }

  class HTMLAnchorElement extends HTMLElement {
    get [Symbol.toStringTag]() { return 'HTMLAnchorElement'; }
    get href() {
      const v = L.getAttribute(this._id, 'href');
      if (v == null) return '';
      return resolveURLRef(String(v), currentLocationHref());
    }
    set href(v) { this.setAttribute('href', String(v == null ? '' : v)); }
    get protocol() { return parseURLParts(this.href).protocol; }
    get host() { return parseURLParts(this.href).host; }
    get hostname() { return parseURLParts(this.href).hostname; }
    get port() { return parseURLParts(this.href).port; }
    get pathname() { return parseURLParts(this.href).pathname; }
    get search() { return parseURLParts(this.href).search; }
    get hash() { return parseURLParts(this.href).hash; }
    get origin() { return parseURLParts(this.href).origin; }
    get target() {
      const v = L.getAttribute(this._id, 'target');
      return v == null ? '' : String(v);
    }
    set target(v) { this.setAttribute('target', String(v == null ? '' : v)); }
    get rel() {
      const v = L.getAttribute(this._id, 'rel');
      return v == null ? '' : String(v);
    }
    set rel(v) { this.setAttribute('rel', String(v == null ? '' : v)); }
    get download() {
      const v = L.getAttribute(this._id, 'download');
      return v == null ? '' : String(v);
    }
    set download(v) { this.setAttribute('download', String(v == null ? '' : v)); }
    get ping() {
      const v = L.getAttribute(this._id, 'ping');
      return v == null ? '' : String(v);
    }
  }

  // ---- URL parsing / resolution (JS side, used by location + <a href>) ----

  const SPECIAL_PORTS = { http: 80, https: 443, ws: 80, wss: 443 };

  function parseURLParts(s) {
    const out = {
      href: String(s || ''), protocol: '', host: '', hostname: '',
      port: '', pathname: '', search: '', hash: '', origin: '',
    };
    let rest = out.href;
    let hash = '';
    let qi = rest.indexOf('?');
    let hi = rest.indexOf('#');
    if (hi >= 0) {
      if (qi >= 0 && qi < hi) hash = rest.slice(hi);
      else hash = rest.slice(hi);
      rest = rest.slice(0, hi);
    }
    if (qi >= 0) {
      out.search = rest.slice(qi);
      rest = rest.slice(0, qi);
    }
    out.hash = hash;
    const m = /^([A-Za-z][A-Za-z0-9+.-]*):(.*)$/.exec(rest);
    if (m) {
      out.protocol = m[1].toLowerCase() + ':';
      rest = m[2];
      const special = out.protocol === 'http:' || out.protocol === 'https:';
      if (special && rest.indexOf('//') === 0) {
        rest = rest.slice(2);
        let auth = rest;
        const pi = auth.indexOf('/');
        if (pi >= 0) {
          out.pathname = rest.slice(pi);
          auth = rest.slice(0, pi);
        } else {
          out.pathname = '/';
        }
        const at = auth.lastIndexOf('@');
        if (at >= 0) auth = auth.slice(at + 1);
        const ci = auth.lastIndexOf(':');
        if (ci > 0) {
          out.hostname = auth.slice(0, ci).toLowerCase();
          out.port = auth.slice(ci + 1);
          if (out.port === String(SPECIAL_PORTS[out.protocol.slice(0, -1)])) out.port = '';
        } else {
          out.hostname = auth.toLowerCase();
        }
        out.host = out.port ? out.hostname + ':' + out.port : out.hostname;
        out.origin = out.protocol + '//' + out.host;
      } else if (special) {
        out.pathname = rest || '/';
        out.origin = out.protocol + '//';
      } else {
        out.pathname = rest;
      }
    } else {
      out.pathname = rest;
    }
    return out;
  }

  function normalizePath(p) {
    const lead = p.indexOf('/') === 0;
    const segs = p.split('/');
    if (lead) segs.shift();
    const stack = [];
    for (let i = 0; i < segs.length; i++) {
      const s = segs[i];
      if (s === '' || s === '.') continue;
      if (s === '..') { if (stack.length) stack.pop(); continue; }
      stack.push(s);
    }
    let out = (lead || stack.length ? '/' : '') + stack.join('/');
    if (lead && out === '/') out = '/';
    return out;
  }

  // Resolve `ref` against `base` (an absolute URL string). Returns '' when the
  // reference cannot be resolved to a supported absolute URL.
  function resolveURLRef(ref, base) {
    const r = String(ref == null ? '' : ref).trim();
    const baseStr = String(base || '');
    if (r === '') return baseStr;
    const b = parseURLParts(baseStr);
    const bSpecial = ['http:', 'https:', 'ws:', 'wss:'].indexOf(b.protocol) >= 0;
    // Absolute URL with a scheme.
    const m = /^([A-Za-z][A-Za-z0-9+.-]*):(.*)$/.exec(r);
    if (m) {
      const scheme = m[1].toLowerCase() + ':';
      if (['http:', 'https:', 'ws:', 'wss:'].indexOf(scheme) < 0) {
        return scheme + m[2]; // mailto:, data:, javascript:, about:, ...
      }
      const rest = m[2];
      let p;
      if (rest.indexOf('//') === 0) {
        // `rest` already carries the authority (`//host/path`); parse it as-is.
        p = parseURLParts(scheme + rest);
      } else {
        p = {
          protocol: scheme, host: '', hostname: '', port: '',
          pathname: rest, search: '', hash: '', origin: scheme + '//',
        };
      }
      const hi = r.indexOf('#');
      p.hash = hi >= 0 ? r.slice(hi) : '';
      p.search = p.search || '';
      return composeParts(p.protocol, p.hostname, p.port, p.pathname || '/', p.search, p.hash);
    }
    if (!bSpecial && b.protocol !== 'file:') return r; // no resolvable absolute base
    // Protocol-relative: //host[/path[/...]]
    if (r.indexOf('//') === 0) {
      const rest = r.slice(2);
      const pi = rest.indexOf('/');
      let auth = pi >= 0 ? rest.slice(0, pi) : rest;
      let path = pi >= 0 ? rest.slice(pi) : '/';
      const at = auth.lastIndexOf('@');
      if (at >= 0) auth = auth.slice(at + 1);
      const ci = auth.lastIndexOf(':');
      let host = '';
      let port = '';
      if (ci > 0) {
        host = auth.slice(0, ci).toLowerCase();
        port = auth.slice(ci + 1);
      } else {
        host = auth.toLowerCase();
      }
      return composeParts(b.protocol, host, port, normalizePath(path), b.search, '');
    }
    // Absolute path: /p/q. The path replaces the base's path, and the query and
    // fragment come from the reference itself (not inherited from the base).
    if (r.indexOf('/') === 0) {
      let ap = r, aq = '', af = '';
      const f1 = ap.indexOf('#');
      if (f1 >= 0) { af = ap.slice(f1); ap = ap.slice(0, f1); }
      const q1 = ap.indexOf('?');
      if (q1 >= 0) { aq = ap.slice(q1); ap = ap.slice(0, q1); }
      return composeParts(b.protocol, b.hostname, b.port, normalizePath(ap), aq, af);
    }
    // Fragment-only: #top
    if (r.indexOf('#') === 0) {
      return composeParts(b.protocol, b.hostname, b.port, b.pathname, b.search, r);
    }
    // Query-only: ?a=1
    if (r.indexOf('?') === 0) {
      return composeParts(b.protocol, b.hostname, b.port, b.pathname, r, b.hash);
    }
    // Relative reference: merge into the base's directory, then normalize.
    const dir = (b.pathname || '/').slice(0, (b.pathname || '/').lastIndexOf('/') + 1);
    if (r === '.' || r === '..' || r.indexOf('./') === 0 || r.indexOf('../') === 0) {
      return composeParts(b.protocol, b.hostname, b.port, normalizePath(dir + r), '', b.hash);
    }
    const qi = r.indexOf('?');
    const pathOnly = qi >= 0 ? r.slice(0, qi) : r;
    const q = qi >= 0 ? r.slice(qi) : '';
    return composeParts(b.protocol, b.hostname, b.port, normalizePath(dir + pathOnly), q, b.hash);
  }

  function composeParts(protocol, hostname, port, path, search, hash) {
    const special = ['http:', 'https:', 'ws:', 'wss:'].indexOf(protocol) >= 0;
    if (port === String(SPECIAL_PORTS[protocol.slice(0, -1)] || 0)) port = '';
    let host = hostname || '';
    if (port) host = host + ':' + port;
    if (special) {
      return protocol + '//' + host + (path || '/') + (search || '') + (hash || '');
    }
    return protocol + (host ? '//' + host : '') + (path || '') + (search || '') + (hash || '');
  }

  // ---- Focus tracking (document.activeElement, focus/blur events) ----

  let activeElementId = 0;
  let windowFocused = false;

  function isEditableId(id) {
    let cur = id;
    let guard = 0;
    while (cur && L.nodeType(cur) === 1 && guard++ < 100000) {
      const v = L.getAttribute(cur, 'contenteditable');
      if (v != null) {
        const s = String(v).toLowerCase();
        if (s === 'false') return 0;
        if (s === '' || s === 'true' || s === 'plaintext-only') return cur;
        return 0;
      }
      cur = parentIdOf(cur);
    }
    return 0;
  }

  function isFocusable(id) {
    if (L.nodeType(id) !== 1) return false;
    const tag = nodeTag(id);
    if (tag === 'input' || tag === 'textarea' || tag === 'select' || tag === 'button') {
      if (L.getAttribute(id, 'disabled') != null) return false;
      return true;
    }
    if (tag === 'a') return L.getAttribute(id, 'href') != null;
    if (tag === 'body' || tag === 'html') return true;
    if (isEditableId(id) === id) return true;
    return false;
  }

  function focusableList() {
    const ids = [];
    walkElements(L.documentId, ids);
    const out = [];
    for (let i = 0; i < ids.length; i++) {
      if (isFocusable(ids[i])) out.push(ids[i]);
    }
    return out;
  }

  function focusElement(id) {
    if (!id || !isFocusable(id)) return;
    if (activeElementId === id) return;
    const el = __wrap(id);
    if (!el) return;
    const prevId = activeElementId;
    activeElementId = id;
    if (prevId) {
      const prev = __wrap(prevId);
      if (prev) {
        dispatch(prev, new FocusEvent('blur', {
          bubbles: false, cancelable: false, relatedTarget: el,
        }));
        dispatch(prev, new FocusEvent('focusout', {
          bubbles: true, cancelable: false, relatedTarget: el,
        }));
      }
    }
    dispatch(el, new FocusEvent('focus', {
      bubbles: false, cancelable: false, relatedTarget: prevId ? __wrap(prevId) : null,
    }));
    dispatch(el, new FocusEvent('focusin', {
      bubbles: true, cancelable: false, relatedTarget: null,
    }));
  }

  function blurActive() {
    if (!activeElementId) return;
    const el = __wrap(activeElementId);
    activeElementId = 0;
    if (el) {
      dispatch(el, new FocusEvent('blur', {
        bubbles: false, cancelable: false, relatedTarget: null,
      }));
      dispatch(el, new FocusEvent('focusout', {
        bubbles: true, cancelable: false, relatedTarget: null,
      }));
    }
  }

  function moveFocus(forward) {
    const list = focusableList();
    if (!list.length) return;
    let idx = -1;
    if (activeElementId) {
      for (let i = 0; i < list.length; i++) {
        if (list[i] === activeElementId) { idx = i; break; }
      }
    }
    let next;
    if (forward) {
      next = idx < 0 ? 0 : (idx + 1) % list.length;
    } else {
      next = idx < 0 ? list.length - 1 : (idx - 1 + list.length) % list.length;
    }
    focusElement(list[next]);
  }

  HTMLElement.prototype.focus = function () { focusElement(this._id); };
  HTMLElement.prototype.blur = function () {
    if (activeElementId === this._id) blurActive();
  };

  // ---- Trusted default actions (invoked by the host via __leanRuntime) ----

  function labelControlId(labelId) {
    const want = L.getAttribute(labelId, 'for');
    const labelable = { input: 1, textarea: 1, select: 1, button: 1 };
    if (want != null && String(want) !== '') {
      const ids = [];
      walkElements(L.documentId, ids);
      for (let i = 0; i < ids.length; i++) {
        const tag = nodeTag(ids[i]);
        if (!labelable[tag]) continue;
        if (L.getAttribute(ids[i], 'id') === String(want)) return ids[i];
      }
      return 0;
    }
    const ids = [];
    walkElements(labelId, ids);
    for (let i = 0; i < ids.length; i++) {
      if (labelable[nodeTag(ids[i])]) return ids[i];
    }
    return 0;
  }

  function nearestLabelAncestor(id) {
    let cur = id;
    let guard = 0;
    while (cur && guard++ < 100000) {
      if (nodeTag(cur) === 'label') return cur;
      cur = parentIdOf(cur);
    }
    return 0;
  }

  function focusTargetFor(id) {
    let cur = id;
    let guard = 0;
    while (cur && L.nodeType(cur) === 1 && guard++ < 100000) {
      if (isFocusable(cur)) return cur;
      const ed = isEditableId(cur);
      if (ed) return ed;
      if (nodeTag(cur) === 'label') {
        const c = labelControlId(cur);
        if (c) return c;
      }
      cur = parentIdOf(cur);
    }
    return 0;
  }

  function toggleCheckable(id, el) {
    const tag = nodeTag(id);
    if (tag !== 'input') return false;
    if (L.getAttribute(id, 'disabled') != null) return false;
    const t = String(L.getAttribute(id, 'type') || 'text').toLowerCase();
    if (t === 'checkbox') {
      const cur = el.checked;
      controlState.set(id, 'checked', cur ? 'false' : 'true');
      return true;
    }
    if (t === 'radio') {
      if (el.checked) return false;
      controlState.set(id, 'checked', 'true');
      const name = L.getAttribute(id, 'name');
      if (name != null && String(name) !== '') uncheckRadios(String(name), id);
      return true;
    }
    return false;
  }

  function activateLabel(labelId) {
    const controlId = labelControlId(labelId);
    if (!controlId) return;
    const el = __wrap(controlId);
    if (!el) return;
    const tag = nodeTag(controlId);
    if (tag === 'input' && (el.type === 'checkbox' || el.type === 'radio')) {
      if (toggleCheckable(controlId, el)) {
        dispatch(el, new Event('input', { bubbles: true, cancelable: false }));
        dispatchChange(el);
      }
      return;
    }
    focusElement(controlId);
  }

  function appendEditableText(id, text) {
    const el = __wrap(id);
    if (!el) return;
    const cur = el.textContent || '';
    el.textContent = cur + String(text);
    if (typeof L.setDirty === 'function') L.setDirty(id);
    dispatchInput(el, String(text), 'insertText');
  }

  function deleteLastEditableChar(id) {
    const el = __wrap(id);
    if (!el) return;
    const cur = el.textContent || '';
    if (cur === '') return;
    el.textContent = cur.slice(0, -1);
    if (typeof L.setDirty === 'function') L.setDirty(id);
    dispatchInput(el, null, 'deleteContentBackward');
  }

  function bodyElementId() {
    const ids = [];
    walkElements(L.documentId, ids);
    for (let i = 0; i < ids.length; i++) {
      if (nodeTag(ids[i]) === 'body') return ids[i];
    }
    return L.documentId;
  }

  function findInteractiveAncestor(id) {
    // Nearest ancestor (or self) that is an <a href>, form control or button.
    let cur = id;
    while (cur) {
      const tag = nodeTag(cur);
      if (tag === 'a' && L.getAttribute(cur, 'href') != null) return cur;
      if (tag === 'input' || tag === 'textarea' || tag === 'select' || tag === 'button' || tag === 'form') {
        if (tag !== 'form') return cur;
      }
      cur = L.parentNode(cur);
    }
    return 0;
  }

  function textLikeControl(id) {
    const tag = nodeTag(id);
    if (tag === 'textarea') return id;
    if (tag === 'input') {
      const t = String(L.getAttribute(id, 'type') || 'text').toLowerCase();
      if (t === 'checkbox' || t === 'radio' || t === 'hidden' || t === 'submit' ||
          t === 'reset' || t === 'button' || t === 'file' || t === 'image' ||
          t === 'range' || t === 'color' || t === 'number') {
        return 0;
      }
      return id;
    }
    return 0;
  }

  // ---- Caret / selection editing model (text-like <input> and <textarea>) ----
  // Selection is persisted in controlState under 'selStart' / 'selEnd' /
  // 'selAnchor' (anchor = fixed end of a shift-extended selection). When the
  // keys are absent the selection is a collapsed caret at the end of the value.
  function textControlValue(id) {
    const el = __wrap(id);
    if (!el) return '';
    return controlValue(el);
  }

  function clampSelectionIndex(n, len) {
    const i = parseInt(n, 10);
    if (isNaN(i) || i < 0) return 0;
    if (i > len) return len;
    return i;
  }

  function resetSelectionState(id) {
    controlState.clear(id, 'selStart');
    controlState.clear(id, 'selEnd');
    controlState.clear(id, 'selAnchor');
  }

  function setSelectionState(id, start, end, anchor) {
    const len = textControlValue(id).length;
    let s = clampSelectionIndex(start, len);
    let e = clampSelectionIndex(end, len);
    if (s > e) { const t = s; s = e; e = t; }
    let a = anchor === undefined || anchor === null ? e : clampSelectionIndex(anchor, len);
    if (a < s) a = s;
    if (a > e) a = e;
    controlState.set(id, 'selStart', s);
    controlState.set(id, 'selEnd', e);
    controlState.set(id, 'selAnchor', a);
  }

  function getSelectionState(id) {
    const len = textControlValue(id).length;
    const rawStart = controlState.get(id, 'selStart');
    const rawEnd = controlState.get(id, 'selEnd');
    const hasStart = rawStart !== undefined && rawStart !== null && rawStart !== '';
    const hasEnd = rawEnd !== undefined && rawEnd !== null && rawEnd !== '';
    let start = hasStart ? clampSelectionIndex(rawStart, len) : len;
    let end = hasEnd ? clampSelectionIndex(rawEnd, len) : len;
    if (start > end) { const t = start; start = end; end = t; }
    const rawAnchor = controlState.get(id, 'selAnchor');
    let anchor = (rawAnchor !== undefined && rawAnchor !== null && rawAnchor !== '')
      ? clampSelectionIndex(rawAnchor, len) : null;
    if (anchor !== null) {
      if (anchor < start) anchor = start;
      if (anchor > end) anchor = end;
    }
    let focus;
    if (start === end) focus = start;
    else if (anchor === start) focus = end;
    else if (anchor === end) focus = start;
    else focus = end;
    if (anchor === null) anchor = focus;
    return { start: start, end: end, anchor: anchor, focus: focus };
  }

  function getSelectionStartOf(id) { return getSelectionState(id).start; }
  function getSelectionEndOf(id) { return getSelectionState(id).end; }

  function setSelectionStartOf(id, v) {
    const len = textControlValue(id).length;
    const s = clampSelectionIndex(v, len);
    const cur = getSelectionState(id);
    let e = cur.end;
    if (s > e) e = s;
    setSelectionState(id, s, e, e);
  }

  function setSelectionEndOf(id, v) {
    const len = textControlValue(id).length;
    const e = clampSelectionIndex(v, len);
    const cur = getSelectionState(id);
    let s = cur.start;
    if (e < s) s = e;
    setSelectionState(id, s, e, e);
  }

  function setSelectionRangeOf(id, start, end, direction) {
    const len = textControlValue(id).length;
    let s = clampSelectionIndex(start === undefined || start === null ? 0 : start, len);
    let e = end === undefined || end === null ? s : clampSelectionIndex(end, len);
    if (s > e) { const t = s; s = e; e = t; }
    const anchor = direction === 'backward' ? s : e;
    setSelectionState(id, s, e, anchor);
  }

  function selectAllTextOf(id) {
    const len = textControlValue(id).length;
    setSelectionState(id, 0, len, len);
  }

  function setRangeTextOf(id, args) {
    if (args.length < 1) {
      throw new TypeError("Failed to execute 'setRangeText' on 'HTMLInputElement': 1 argument required, but only 0 present.");
    }
    const value = textControlValue(id);
    const len = value.length;
    const sel = getSelectionState(id);
    const replacement = String(args[0] == null ? '' : args[0]);
    let start, end, mode;
    if (args.length < 2) {
      start = sel.start; end = sel.end; mode = 'preserve';
    } else if (args.length < 3) {
      start = clampSelectionIndex(args[1], len); end = start; mode = 'preserve';
    } else {
      start = clampSelectionIndex(args[1], len);
      end = clampSelectionIndex(args[2], len);
      if (start > end) { const t = start; start = end; end = t; }
      mode = args.length >= 4 ? String(args[3]) : 'preserve';
    }
    const next = value.slice(0, start) + replacement + value.slice(end);
    controlState.set(id, 'value', next);
    const newLen = next.length;
    const insertEnd = Math.min(start + replacement.length, newLen);
    if (mode === 'select') {
      setSelectionState(id, start, insertEnd, insertEnd);
    } else if (mode === 'default') {
      setSelectionState(id, insertEnd, insertEnd, insertEnd);
    } else {
      const delta = replacement.length - (end - start);
      let s = sel.start, e = sel.end;
      if (s > end) s += delta; else if (s >= start) s = insertEnd;
      if (e > end) e += delta; else if (e >= start) e = insertEnd;
      s = clampSelectionIndex(s, newLen);
      e = clampSelectionIndex(e, newLen);
      if (s > e) { const t = s; s = e; e = t; }
      setSelectionState(id, s, e, e);
    }
    if (typeof L.setDirty === 'function') L.setDirty(id);
  }

  function insertTextAtSelection(id, text) {
    const el = __wrap(id);
    if (!el) return;
    const s = String(text == null ? '' : text);
    const value = controlValue(el);
    const sel = getSelectionState(id);
    const next = value.slice(0, sel.start) + s + value.slice(sel.end);
    controlState.set(id, 'value', next);
    const caret = sel.start + s.length;
    setSelectionState(id, caret, caret, caret);
    if (typeof L.setDirty === 'function') L.setDirty(id);
    dispatchInput(el, s, 'insertText');
  }

  function deleteBackwardAtSelection(id) {
    const el = __wrap(id);
    if (!el) return;
    const value = controlValue(el);
    const sel = getSelectionState(id);
    let start = sel.start;
    let end = sel.end;
    if (start === end) {
      if (start === 0) return;
      start = start - 1;
    }
    const next = value.slice(0, start) + value.slice(end);
    controlState.set(id, 'value', next);
    setSelectionState(id, start, start, start);
    if (typeof L.setDirty === 'function') L.setDirty(id);
    dispatchInput(el, null, 'deleteContentBackward');
  }

  function deleteForwardAtSelection(id) {
    const el = __wrap(id);
    if (!el) return;
    const value = controlValue(el);
    const sel = getSelectionState(id);
    let start = sel.start;
    let end = sel.end;
    if (start === end) {
      if (end >= value.length) return;
      end = end + 1;
    }
    const next = value.slice(0, start) + value.slice(end);
    controlState.set(id, 'value', next);
    setSelectionState(id, start, start, start);
    if (typeof L.setDirty === 'function') L.setDirty(id);
    dispatchInput(el, null, 'deleteContentForward');
  }

  function moveCaretTo(id, focus, extendSelection) {
    const sel = getSelectionState(id);
    if (extendSelection) {
      setSelectionState(id, sel.anchor, focus, sel.anchor);
    } else {
      setSelectionState(id, focus, focus, focus);
    }
  }

  function moveCaretHorizontal(id, delta, extendSelection) {
    const len = textControlValue(id).length;
    const sel = getSelectionState(id);
    if (!extendSelection && sel.start !== sel.end) {
      moveCaretTo(id, delta < 0 ? sel.start : sel.end, false);
      return;
    }
    const from = extendSelection ? sel.focus : sel.start;
    let next = from + delta;
    if (next < 0) next = 0;
    if (next > len) next = len;
    moveCaretTo(id, next, extendSelection);
  }

  function textareaLineBounds(value, pos) {
    const start = pos === 0 ? 0 : value.lastIndexOf('\n', pos - 1) + 1;
    let end = value.indexOf('\n', pos);
    if (end < 0) end = value.length;
    return { start: start, end: end, col: pos - start };
  }

  function moveCaretVertical(id, up, extendSelection) {
    const value = textControlValue(id);
    const sel = getSelectionState(id);
    if (!extendSelection && sel.start !== sel.end) {
      moveCaretTo(id, up ? sel.start : sel.end, false);
      return;
    }
    if (nodeTag(id) !== 'textarea') {
      // Single-line input: ArrowUp behaves like Home, ArrowDown like End.
      moveCaretTo(id, up ? 0 : value.length, extendSelection);
      return;
    }
    const from = extendSelection ? sel.focus : sel.start;
    const info = textareaLineBounds(value, from);
    let target;
    if (up) {
      if (info.start === 0) {
        target = 0;
      } else {
        const prevStart = info.start <= 1 ? 0 : value.lastIndexOf('\n', info.start - 2) + 1;
        target = Math.min(prevStart + info.col, info.start - 1);
      }
    } else if (info.end >= value.length) {
      target = value.length;
    } else {
      const nextStart = info.end + 1;
      let nextEnd = value.indexOf('\n', nextStart);
      if (nextEnd < 0) nextEnd = value.length;
      target = Math.min(nextStart + info.col, nextEnd);
    }
    moveCaretTo(id, target, extendSelection);
  }

  function appendText(id, text) {
    insertTextAtSelection(id, text);
  }

  function deleteLastChar(id) {
    deleteBackwardAtSelection(id);
  }

  function formOf(id) {
    const fid = L.closest(id, 'form');
    return fid ? __wrap(fid) : null;
  }

  function serializeForm(form, submitter) {
    const pairs = [];
    const els = form.elements;
    for (let i = 0; i < els.length; i++) {
      const c = els[i];
      const tag = nodeTag(c._id);
      const name = c.name !== undefined ? String(c.name) : '';
      if (tag === 'input') {
        const t = c.type;
        if (t === 'submit') { if (submitter && c._id === submitter._id) pairs.push([name, c.value]); continue; }
        if (t === 'reset' || t === 'button' || t === 'image' || t === 'file') continue;
        if (t === 'checkbox' || t === 'radio') { if (c.checked) pairs.push([name, c.value]); continue; }
        pairs.push([name, c.value]);
        continue;
      }
      if (tag === 'textarea') { pairs.push([name, c.value]); continue; }
      if (tag === 'select') {
        const opts = c.options;
        let any = false;
        for (let k = 0; k < opts.length; k++) {
          if (opts[k].selected) { pairs.push([name, opts[k].value]); any = true; }
        }
        if (!any && opts.length) pairs.push([name, opts[0].value]);
        continue;
      }
      if (tag === 'button') {
        if (submitter && c._id === submitter._id) pairs.push([name, c.value]);
      }
    }
    return pairs;
  }

  function defaultSubmit(form, submitter) {
    if (typeof L.navigate !== 'function') return; // mock / one-shot: no navigation
    const method = String(form.method || 'get').toLowerCase();
    const pairs = serializeForm(form, submitter);
    const body = pairs
      .map(function (p) { return encodeURIComponent(p[0]) + '=' + encodeURIComponent(p[1]); })
      .join('&');
    let url = form.action || currentLocationHref();
    const hi = url.indexOf('#');
    if (hi >= 0) url = url.slice(0, hi);
    if (method === 'post') {
      if (typeof L.navigatePost === 'function') L.navigatePost(url, body);
      else L.navigate(url, false); // older runtimes without POST navigation
      setLiveURL(url);
      return;
    }
    if (body !== '') {
      url = url + (url.indexOf('?') >= 0 ? '&' : '?') + body;
    }
    L.navigate(url, false);
    setLiveURL(url);
  }

  function defaultClick(id, event) {
    // Climb to the nearest element (clicks land on text nodes inside links).
    let tid = id;
    while (tid && L.nodeType(tid) !== 1) tid = L.parentNode(tid);
    if (!tid) return;
    const el = __wrap(tid);
    if (!el) return;
    const tag = nodeTag(tid);
    if (['a', 'input', 'textarea', 'select', 'button', 'label'].indexOf(tag) < 0) {
      // Not interactive itself: activate the nearest interactive ancestor.
      const inter = findInteractiveAncestor(tid);
      if (inter) {
        defaultClick(inter, event);
        return;
      }
      const lab = nearestLabelAncestor(tid);
      if (lab) defaultClick(lab, event);
      return;
    }
    if (tag === 'label') {
      activateLabel(tid);
      return;
    }
    if (tag === 'a') {
      const href = L.getAttribute(tid, 'href');
      if (href == null) return;
      const abs = resolveURLRef(String(href), currentLocationHref());
      if (!abs) return;
      const protocol = parseURLParts(abs).protocol;
      let follow = ['http:', 'https:', 'ws:', 'wss:', 'about:'].indexOf(protocol) >= 0;
      if (!follow && protocol === 'file:') {
        // A file: link is followed only from a file: (or schemeless) page, so a
        // web page cannot drive top-level navigation into the local filesystem.
        const curProtocol = parseURLParts(currentLocationHref()).protocol;
        follow = curProtocol === 'file:' || curProtocol === '';
      }
      if (!follow) return; // mailto:, javascript: etc. are ignored in M4
      if (typeof L.navigate === 'function') L.navigate(abs, false);
      return;
    }
    if (tag === 'input') {
      const t = String(L.getAttribute(tid, 'type') || 'text').toLowerCase();
      if (t === 'checkbox') {
        const now = controlState.get(tid, 'checked');
        const next = now === undefined || now === null ? (L.getAttribute(tid, 'checked') != null ? 'false' : 'true')
          : (now === 'true' ? 'false' : 'true');
        controlState.set(tid, 'checked', next);
        dispatch(el, new Event('input', { bubbles: true, cancelable: false }));
        dispatchChange(el);
        return;
      }
      if (t === 'radio') {
        if (controlState.get(tid, 'checked') === 'true') return;
        controlState.set(tid, 'checked', 'true');
        const name = L.getAttribute(tid, 'name');
        if (name != null && String(name) !== '') uncheckRadios(String(name), tid);
        dispatch(el, new Event('input', { bubbles: true, cancelable: false }));
        dispatchChange(el);
        return;
      }
      if (t === 'submit' || t === 'image') {
        const f = formOf(tid);
        if (f) defaultSubmit(f, el);
        else if (typeof L.navigate === 'function') L.navigate(currentLocationHref(), false);
        return;
      }
      if (t === 'reset') {
        const f = formOf(tid);
        if (f) f.reset();
        return;
      }
      if (t === 'button') return;
      // Text-like input: focus only (handled by the mousedown default).
    }
    if (tag === 'button') {
      const t = String(L.getAttribute(tid, 'type') || 'submit').toLowerCase();
      const f = formOf(tid);
      if (t === 'submit') { if (f) f.submit(); }
      else if (t === 'reset') { if (f) f.reset(); }
      return;
    }
    if (tag === 'select') {
      const opts = el.options;
      if (opts.length < 2) return;
      const cur = el.selectedIndex < 0 ? 0 : el.selectedIndex;
      el.selectedIndex = (cur + 1) % opts.length;
      dispatchChange(el);
      return;
    }
    if (tag === 'textarea') {
      // Clicking a textarea only focuses it (handled by mousedown).
    }
  }

  function defaultKeyDown(id, key, modifiers) {
    const el = id ? __wrap(id) : null;
    if (!el) return;
    const tag = nodeTag(id);
    const mods = modifiers || {};
    if (tag === 'textarea' || tag === 'input') {
      if (textLikeControl(id) !== id) {
        // checkbox / radio / button-type input: Space toggles, Enter activates.
        const t = String(L.getAttribute(id, 'type') || 'text').toLowerCase();
        if (key === ' ' && (t === 'checkbox')) {
          defaultClick(id, null);
          return;
        }
        if (t === 'radio' && (key === ' ')) {
          defaultClick(id, null);
          return;
        }
        if (key === 'Enter' && (t === 'submit' || t === 'image')) {
          defaultClick(id, null);
          return;
        }
        if (key === ' ' && (t === 'button' || t === 'reset')) {
          defaultClick(id, null);
          return;
        }
        return;
      }
      if (key === 'Tab') { moveFocus(!mods.shiftKey); return; }
      if (key === 'Escape') { blurActive(); return; }
      if (key === 'Enter') {
        if (tag === 'textarea') {
          insertTextAtSelection(id, '\n');
        } else {
          const f = formOf(id);
          if (f) f.submit();
        }
        return;
      }
      if (key === 'Backspace') { deleteBackwardAtSelection(id); return; }
      if (key === 'Delete') { deleteForwardAtSelection(id); return; }
      if (key === 'ArrowLeft') { moveCaretHorizontal(id, -1, !!mods.shiftKey); return; }
      if (key === 'ArrowRight') { moveCaretHorizontal(id, 1, !!mods.shiftKey); return; }
      if (key === 'ArrowUp') { moveCaretVertical(id, true, !!mods.shiftKey); return; }
      if (key === 'ArrowDown') { moveCaretVertical(id, false, !!mods.shiftKey); return; }
      if (key === 'Home') { moveCaretTo(id, 0, !!mods.shiftKey); return; }
      if (key === 'End') { moveCaretTo(id, textControlValue(id).length, !!mods.shiftKey); return; }
      if (key.length === 1 && !mods.ctrlKey && !mods.metaKey && !mods.altKey) {
        insertTextAtSelection(id, key);
      }
      return;
    }
    if (isEditableId(id) === id) {
      if (key === 'Tab') { moveFocus(!mods.shiftKey); return; }
      if (key === 'Escape') { blurActive(); return; }
      if (key === 'Enter') { appendEditableText(id, '\n'); return; }
      if (key === 'Backspace') { deleteLastEditableChar(id); return; }
      if (key === 'ArrowLeft' || key === 'ArrowRight' || key === 'ArrowUp' || key === 'ArrowDown') {
        return; // caret movement not implemented in M4
      }
      if (key.length === 1 && !mods.ctrlKey && !mods.metaKey && !mods.altKey) {
        appendEditableText(id, key);
      }
      return;
    }
    if (tag === 'select') {
      if (key === 'ArrowDown' || key === 'ArrowRight') {
        const opts = el.options;
        if (opts.length) {
          const cur = el.selectedIndex < 0 ? 0 : el.selectedIndex;
          el.selectedIndex = Math.min(cur + 1, opts.length - 1);
          dispatchChange(el);
        }
        return;
      }
      if (key === 'ArrowUp' || key === 'ArrowLeft') {
        const opts = el.options;
        if (opts.length) {
          const cur = el.selectedIndex < 0 ? 0 : el.selectedIndex;
          el.selectedIndex = Math.max(cur - 1, 0);
          dispatchChange(el);
        }
        return;
      }
      if (key === 'Tab') { moveFocus(!mods.shiftKey); return; }
      if (key === 'Escape') { blurActive(); return; }
    }
    if (tag === 'a') {
      if (key === 'Enter') { defaultClick(id, null); return; }
      if (key === 'Tab') { moveFocus(!mods.shiftKey); return; }
    }
    if (tag === 'button') {
      if (key === 'Enter' || key === ' ') { defaultClick(id, null); return; }
      if (key === 'Tab') { moveFocus(!mods.shiftKey); return; }
    }
    if (key === 'Tab') { moveFocus(!mods.shiftKey); return; }
    if (key === 'Escape' && activeElementId === id) { blurActive(); return; }
  }

  HTMLElement.prototype.click = function () {
    const ev = new MouseEvent('click', { bubbles: true, cancelable: true });
    ev.isTrusted = false;
    dispatch(this, ev);
    if (!ev.defaultPrevented) defaultClick(this._id, ev);
  };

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
    get URL() {
      if (typeof L.navigate === 'function') return currentLocationHref();
      return L.docURL || 'about:blank';
    }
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
    get cookie() {
      if (typeof L.cookieGet !== 'function') return '';
      return String(L.cookieGet() || '');
    }
    set cookie(v) {
      if (typeof L.cookieSet !== 'function') return;
      L.cookieSet(String(v == null ? '' : v));
    }
    get activeElement() {
      if (!activeElementId) return this.body || null;
      return __wrap(activeElementId);
    }
    hasFocus() { return windowFocused; }
    get forms() {
      const ids = [];
      walkElements(this._id, ids);
      const out = [];
      for (let i = 0; i < ids.length; i++) {
        if (nodeTag(ids[i]) === 'form') out.push(__wrap(ids[i]));
      }
      return out;
    }
    get links() {
      const ids = [];
      walkElements(this._id, ids);
      const out = [];
      for (let i = 0; i < ids.length; i++) {
        if (nodeTag(ids[i]) === 'a' && L.getAttribute(ids[i], 'href') != null) {
          out.push(__wrap(ids[i]));
        }
      }
      return out;
    }
    get anchors() { return this.links; }
  }

  function __wrap(id) {
    if (!id) return null;
    const cached = wrapCache.get(id);
    if (cached) return cached;
    const t = L.nodeType(id);
    let w = null;
    if (t === 1) {
      const tag = String(L.nodeName(id)).toLowerCase();
      if (tag === 'input') w = new HTMLInputElement(id);
      else if (tag === 'textarea') w = new HTMLTextAreaElement(id);
      else if (tag === 'select') w = new HTMLSelectElement(id);
      else if (tag === 'option') w = new HTMLOptionElement(id);
      else if (tag === 'button') w = new HTMLButtonElement(id);
      else if (tag === 'form') w = new HTMLFormElement(id);
      else if (tag === 'a') w = new HTMLAnchorElement(id);
      else w = new HTMLElement(id);
    } else if (t === 3) w = new Text(id);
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

  function drainTimers(limitMs) {
    let maxDue = limitMs !== undefined ? limitMs : 1000;
    let count = 0;
    while (count < 256) {
      let best = null;
      for (const t of timers.values()) {
        if (t.cancelled) continue;
        if (t.due > maxDue) continue;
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

  // M4: live document URL. In live runtimes the prelude owns it (updated by
  // pushState, hash changes and navigation requests); one-shot / mock
  // runtimes have no `L.navigate`, so the host-owned `L.locationHref`
  // stays the source of truth there.
  let liveURL = 'about:blank';
  (function initLiveURL() {
    if (typeof L.liveURL === 'string' && L.liveURL !== '') liveURL = L.liveURL;
    else if (typeof L.locationHref === 'string' && L.locationHref !== '') liveURL = L.locationHref;
    else if (typeof L.docURL === 'string' && L.docURL !== '') liveURL = L.docURL;
  })();

  function currentLocationHref() {
    if (typeof L.navigate === 'function') return liveURL;
    const href = (typeof L.locationHref === 'string' && L.locationHref !== '') ? L.locationHref : liveURL;
    return href;
  }

  function setLiveURL(u) {
    const s = String(u == null ? '' : u);
    if (s === '') return;
    liveURL = s;
    if (L.locationHref !== undefined) {
      try { L.locationHref = s; } catch (e) { /* read-only in some hosts */ }
    }
  }

  function navigateRef(ref, replace) {
    if (typeof L.navigate !== 'function') return; // mock / one-shot: no navigation
    const raw = String(ref == null ? '' : ref).trim();
    if (raw === '') return;
    const abs = resolveURLRef(raw, currentLocationHref());
    if (!abs) return;
    L.navigate(abs, !!replace);
    setLiveURL(abs);
  }

  function parseCur() { return parseURLParts(currentLocationHref()); }

  const locationObj = {
    get href() { return currentLocationHref(); },
    set href(v) { navigateRef(v, false); },
    get protocol() { return parseCur().protocol; },
    set protocol(v) {
      const p = String(v == null ? '' : v).toLowerCase();
      if (!/^[a-z][a-z0-9+.-]*:?$/.test(p)) return;
      if (p[p.length - 1] !== ':') p += ':';
      const cur = parseCur();
      navigateRef(composeParts(p, cur.hostname, cur.port, cur.pathname, cur.search, cur.hash), false);
    },
    get host() { return parseCur().host; },
    set host(v) {
      const cur = parseCur();
      const s = String(v == null ? '' : v);
      const ci = s.lastIndexOf(':');
      const hostname = ci > 0 ? s.slice(0, ci) : s;
      const port = ci > 0 ? s.slice(ci + 1) : '';
      navigateRef(composeParts(cur.protocol, hostname, port, cur.pathname, cur.search, cur.hash), false);
    },
    get hostname() { return parseCur().hostname; },
    set hostname(v) {
      const cur = parseCur();
      navigateRef(composeParts(cur.protocol, String(v == null ? '' : v), cur.port, cur.pathname, cur.search, cur.hash), false);
    },
    get port() { return parseCur().port; },
    set port(v) {
      const cur = parseCur();
      navigateRef(composeParts(cur.protocol, cur.hostname, String(v == null ? '' : v), cur.pathname, cur.search, cur.hash), false);
    },
    get pathname() { return parseCur().pathname; },
    set pathname(v) {
      const cur = parseCur();
      let p = String(v == null ? '' : v);
      if (p === '') p = '/';
      if (p.indexOf('/') !== 0) p = '/' + p;
      navigateRef(composeParts(cur.protocol, cur.hostname, cur.port, p, cur.search, cur.hash), false);
    },
    get search() { return parseCur().search; },
    set search(v) {
      const cur = parseCur();
      let s = String(v == null ? '' : v);
      if (s !== '' && s[0] !== '?') s = '?' + s;
      if (s === cur.search) return;
      navigateRef(composeParts(cur.protocol, cur.hostname, cur.port, cur.pathname, s, cur.hash), false);
    },
    get hash() { return parseCur().hash; },
    set hash(v) {
      const cur = parseCur();
      let s = String(v == null ? '' : v);
      if (s === '') return;
      if (s[0] !== '#') s = '#' + s;
      if (s === cur.hash) return;
      navigateRef(composeParts(cur.protocol, cur.hostname, cur.port, cur.pathname, cur.search, s), false);
    },
    get origin() { return parseCur().origin; },
    get ancestorOrigins() { return []; },
    assign(url) { navigateRef(url, false); },
    replace(url) { navigateRef(url, true); },
    reload() { if (typeof L.reloadPage === 'function') L.reloadPage(); },
    toString() { return this.href; },
  };

  let liveHistoryLen = Math.max(1, Number(L.historyLength) || 1);

  const historyObj = {
    get length() {
      return liveHistoryLen >= 1 ? liveHistoryLen : 1;
    },
    get state() {
      const raw = controlState.get(0, 'history.state');
      if (raw === undefined || raw === null || raw === '') return null;
      try { return JSON.parse(raw); } catch (e) { return null; }
    },
    pushState(state, title, url) {
      if (arguments.length < 1) {
        throw new TypeError("Failed to execute 'pushState' on 'History': 1 argument required, but only 0 present.");
      }
      historyObj.__update(state, url, false);
    },
    replaceState(state, title, url) {
      if (arguments.length < 1) {
        throw new TypeError("Failed to execute 'replaceState' on 'History': 1 argument required, but only 0 present.");
      }
      historyObj.__update(state, url, true);
    },
    __update(state, url, replace) {
      const raw = (state === undefined || state === null) ? 'null' : JSON.stringify(state);
      controlState.set(0, 'history.state', raw);
      if (typeof L.historyPush !== 'function') return;
      const u = (url === undefined || url === null || String(url) === '') ? null : String(url);
      const abs = L.historyPush(raw, u, replace);
      if (abs) {
        setLiveURL(abs);
        if (!replace) liveHistoryLen += 1;
      }
    },
    back() { if (typeof L.historyBack === 'function') L.historyBack(); },
    forward() { if (typeof L.historyForward === 'function') L.historyForward(); },
    go(delta) {
      if (typeof L.historyGo !== 'function') return;
      const n = delta === undefined || delta === null ? 0 : parseInt(delta, 10);
      L.historyGo(isNaN(n) ? 0 : n);
    },
    onpopstate: null,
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
  global.history = historyObj;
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

  L.tick = function (ms) {
    const m = Number(ms);
    if (!isFinite(m) || m <= 0) return 0;
    clock += m;
    return drainTimers(clock);
  };

  // Number of milliseconds until the next pending timer fires; -1 when
  // nothing is pending (or the runtime is absent).
  L.nextTimerInMs = function () {
    let next = Infinity;
    for (const t of timers.values()) {
      if (t.cancelled) continue;
      if (t.due < next) next = t.due;
    }
    if (!isFinite(next)) return -1;
    return Math.max(0, Math.floor(next - clock));
  };

  // Number of timers that are not cancelled.
  L.pendingTimers = function () {
    let n = 0;
    for (const t of timers.values()) if (!t.cancelled) n++;
    return n;
  };

  // Viewport width in CSS pixels, evaluated dynamically each time parseCssWidthQuery
  // (and thereby window.matchMedia) is called, so CSS width media queries reflect
  // the actual current viewport rather than a stale snapshot.
  function viewportWidth() {
    const w = Math.min(
      typeof window.innerWidth === 'number' ? window.innerWidth : 0,
      typeof window.outerWidth === 'number' ? window.outerWidth : 0
    );
    return Math.max(0, Math.min(w, 8192));
  }

  function parseCssWidthQuery(query) {
    // Parse a CSS width query like "(min-width: Npx)", "(max-width: Npx)",
    // "(orientation: portrait|landscape)", and/or "not"/"and" composition.
    const normalized = query.trim().toLowerCase();
    // Match parentheses and their contents
    const parts = normalized.split(/\s+/);
    let minW = null, maxW = null, orientation = null, notComposed = true;
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i];
      if (p === 'and' || p === 'not') {
        // Composition operators; for simplicity, we just track them.
        if (p === 'not') notComposed = false;
        continue;
      }
      const m = p.match(/^\((min|max)-width:\s*(\d+)px\)$/);
      if (m) {
        if (m[1] === 'min') minW = parseInt(m[2]);
        else maxW = parseInt(m[2]);
      } else if (p === 'orientation:portrait' || p === 'orientation:landscape') {
        orientation = p;
      }
    }
    // Orientation handling (simple)
    let isPortrait = false, isLandscape = false;
    if (orientation === 'orientation:portrait') isPortrait = true;
    if (orientation === 'orientation:landscape') isLandscape = true;

    // Check the query against the current viewport width
    let matches = true;
    if (minW !== null && viewportWidth() < minW) matches = false;
    if (maxW !== null && viewportWidth() > maxW) matches = false;
    if (notComposed && !isPortrait && !isLandscape) {
      // If no orientation specified, just check width
    }
    // If orientation is specified, also check it
    if (orientation) {
      if (orientation === 'orientation:portrait' && !isPortrait) matches = false;
      if (orientation === 'orientation:landscape' && !isLandscape) matches = false;
    }
    return matches;
  }

  window.matchMedia = function (query) {
    // Dynamically read viewport width for each call so matchMedia evaluates
    // against the actual current viewport, not a stale cached value.
    const w = Math.min(
      typeof window.innerWidth === 'number' ? window.innerWidth : 0,
      typeof window.outerWidth === 'number' ? window.outerWidth : 0
    );
    const viewportWidth = w.clamp(0, 8192);

    // Temporarily override the module-level viewportWidth for this call
    const prevViewportWidth = viewportWidth;
    // We can't change the const, so re-evaluate parseCssWidthQuery inline
    // with the dynamic width. To avoid duplicating the function logic, we
    // re-parse using a closure approach: compute matches right here.
    const normalized = query.trim().toLowerCase();
    const parts = normalized.split(/\s+/);
    let minW = null, maxW = null, orientation = null, notComposed = true;
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i];
      if (p === 'and' || p === 'not') {
        if (p === 'not') notComposed = false;
        continue;
      }
      const m = p.match(/^\((min|max)-width:\s*(\d+)px\)$/);
      if (m) {
        if (m[1] === 'min') minW = parseInt(m[2]);
        else maxW = parseInt(m[2]);
      } else if (p === 'orientation:portrait' || p === 'orientation:landscape') {
        orientation = p;
      }
    }
    let matches = true;
    if (minW !== null && viewportWidth < minW) matches = false;
    if (maxW !== null && viewportWidth > maxW) matches = false;
    if (notComposed && !isPortrait && !isLandscape) {
      // no orientation specified, just check width
    }
    let isPortrait = false, isLandscape = false;
    if (orientation === 'orientation:portrait') isPortrait = true;
    if (orientation === 'orientation:landscape') isLandscape = true;
    if (orientation) {
      if (orientation === 'orientation:portrait' && !isPortrait) matches = false;
      if (orientation === 'orientation:landscape' && !isLandscape) matches = false;
    }
    return {
      matches,
      media: query,
      onchange: null,
      addEventListener: function () {},
      removeEventListener: function () {},
      addListener: function () {},
      dispatchEvent: function () { return false; }
    };
  };

  // stopRequested is set to true when the shell calls Engine::stop()
  // (or when an in-flight fetch is aborted). The shell can poll this flag.
  L.stopRequested = false;

  function runtimeElementId(nodeId) {
    let tid = nodeId;
    let guard = 0;
    while (tid && L.nodeType(tid) !== 1 && guard++ < 100000) tid = L.parentNode(tid);
    return tid && L.nodeType(tid) === 1 ? tid : 0;
  }

  function trustedMouseEvent(type, x, y, cancelable) {
    const ev = new MouseEvent(type, {
      bubbles: true,
      cancelable: !!cancelable,
      clientX: x,
      clientY: y,
      button: 0,
      detail: 1,
    });
    ev.isTrusted = true;
    return ev;
  }

  global.__leanRuntime = {
    mouseClick(nodeId, x, y) {
      const tid = runtimeElementId(nodeId);
      if (!tid) return;
      const el = __wrap(tid);
      if (!el) return;

      const down = trustedMouseEvent('mousedown', x, y, true);
      dispatch(el, down);
      if (!down.defaultPrevented) {
        const fid = focusTargetFor(tid);
        if (fid) focusElement(fid);
      }

      let toggled = false;
      const tag = nodeTag(tid);
      if (tag === 'input') {
        const t = String(L.getAttribute(tid, 'type') || 'text').toLowerCase();
        if ((t === 'checkbox' || t === 'radio') && toggleCheckable(tid, el)) {
          toggled = true;
          dispatch(el, new Event('input', { bubbles: true, cancelable: false }));
          dispatchChange(el);
        }
      }

      dispatch(el, trustedMouseEvent('mouseup', x, y, true));

      const ev = trustedMouseEvent('click', x, y, true);
      dispatch(el, ev);
      if (!ev.defaultPrevented) {
        if (toggled) return;
        if (nodeTag(tid) === 'label') activateLabel(tid);
        else defaultClick(tid, ev);
      }
    },
    mouseDown(nodeId, x, y) {
      const tid = runtimeElementId(nodeId);
      if (!tid) return;
      const el = __wrap(tid);
      if (!el) return;
      const ev = trustedMouseEvent('mousedown', x, y, true);
      dispatch(el, ev);
      if (!ev.defaultPrevented) {
        const fid = focusTargetFor(tid);
        if (fid) focusElement(fid);
      }
    },
    mouseUp(nodeId, x, y) {
      const tid = runtimeElementId(nodeId);
      if (!tid) return;
      const el = __wrap(tid);
      if (!el) return;
      dispatch(el, trustedMouseEvent('mouseup', x, y, true));
    },
    mouseMove(nodeId, x, y) {
      const tid = runtimeElementId(nodeId);
      if (!tid) return;
      const el = __wrap(tid);
      if (!el) return;
      dispatch(el, trustedMouseEvent('mousemove', x, y, false));
    },
    keyDown(key) {
      const k = String(key == null ? '' : key);
      const tid = activeElementId || bodyElementId();
      if (!tid) return;
      const el = __wrap(tid);
      if (!el) return;
      const down = new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true });
      down.isTrusted = true;
      dispatch(el, down);
      if (!down.defaultPrevented) {
        defaultKeyDown(tid, k, {
          shiftKey: !!down.shiftKey,
          ctrlKey: !!down.ctrlKey,
          altKey: !!down.altKey,
          metaKey: !!down.metaKey,
        });
      }
      const up = new KeyboardEvent('keyup', { key: k, bubbles: true, cancelable: true });
      up.isTrusted = true;
      dispatch(el, up);
    },
    inputText(text) {
      const s = String(text == null ? '' : text);
      if (!activeElementId) return;
      if (textLikeControl(activeElementId) === activeElementId) {
        appendText(activeElementId, s);
        return;
      }
      const ed = isEditableId(activeElementId);
      if (ed) appendEditableText(ed, s);
    },
    windowFocus(focused) {
      const next = !!focused;
      windowFocused = next;
      dispatch(global, new Event(next ? 'focus' : 'blur', { bubbles: false, cancelable: false }));
    },
  };
})(typeof globalThis !== 'undefined' ? globalThis : this);
