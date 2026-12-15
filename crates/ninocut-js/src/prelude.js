(function () {
  "use strict";

  var g = globalThis;
  if (g.__ninocut_internal) {
    return;
  }

  // Limits are replaced by install() before any user script runs.
  var MAX_OPS = 4096;
  var MAX_CONSOLE = 1024;
  var MAX_CONSOLE_BYTES = 8192;
  var MAX_TEXT = 65536;
  var MAX_ATTR = 4096;
  var MAX_CLASS = 128;
  var MAX_NODES = 4096;
  var MAX_TIMERS = 1024;
  var MAX_TIMER_DELAY = 86400000;
  var MAX_RAF = 1024;
  var MAX_EVENTS = 1024;
  var MAX_OUTPUT = 4194304;

  var nowMs = 0;
  var startTimeMs = 0;
  var ops = [];
  var opsBytes = 0;
  var consoleCount = 0;
  var limitHit = null;
  var timerRegistry = new Map();
  var nextTimerId = 1;
  var rafRegistry = new Map();
  var nextRafId = 1;
  var nodesById = new Map();
  var documentOrder = [];
  var documentListeners = new Map();
  var installed = false;
  var rngState = 1;
  var version = "0.1.0";

  var imul = Math.imul;
  var nativeDate = Date;

  function resourceLimit(kind, message) {
    if (limitHit === null) {
      limitHit = kind;
    }
    throw new RangeError("NinoCut resource limit exceeded: " + message);
  }

  function pushOp(op, size) {
    if (ops.length >= MAX_OPS) {
      resourceLimit("operations", "queued host operations");
    }
    var cost = typeof size === "number" ? size : 0;
    if (opsBytes + cost > MAX_OUTPUT) {
      resourceLimit("output", "captured host operations");
    }
    opsBytes += cost;
    ops.push(op);
  }

  function textOf(value) {
    if (value === null || value === undefined) {
      return "";
    }
    var text = String(value);
    if (text.length > MAX_TEXT) {
      resourceLimit("text", "element text");
    }
    return text;
  }

  function attributeValueOf(value) {
    var text = String(value);
    if (text.length > MAX_ATTR) {
      resourceLimit("attribute", "attribute or style value");
    }
    return text;
  }

  function classNameOf(value) {
    var text = String(value);
    if (text.length > MAX_CLASS) {
      resourceLimit("attribute", "class name");
    }
    if (text.length === 0) {
      throw new TypeError("class name must not be empty");
    }
    if (/[\s]/.test(text)) {
      throw new TypeError("class name must not contain whitespace");
    }
    return text;
  }

  function now() {
    return nowMs;
  }

  function random() {
    rngState = (rngState + 0x6d2b79f5) >>> 0;
    var t = rngState;
    t = imul(t ^ (t >>> 15), t | 1);
    t = (t + imul(t ^ (t >>> 7), t | 61)) ^ 0;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  }

  function seedFromString(value) {
    var text = String(value);
    var hash = 2166136261;
    for (var i = 0; i < text.length; i += 1) {
      hash = imul(hash ^ text.charCodeAt(i), 16777619);
    }
    return (hash >>> 0) || 1;
  }

  function formatValue(value) {
    if (typeof value === "string") {
      return value;
    }
    if (value === null) {
      return "null";
    }
    if (value === undefined) {
      return "undefined";
    }
    if (typeof value === "function") {
      return "[Function " + (value.name || "anonymous") + "]";
    }
    if (typeof value === "number" || typeof value === "boolean" || typeof value === "bigint") {
      return String(value);
    }
    if (typeof value === "symbol") {
      return String(value);
    }
    try {
      var json = JSON.stringify(value);
      if (json !== undefined) {
        return json;
      }
    } catch (_ignored) {
      // Fall through to a generic description.
    }
    try {
      return String(value);
    } catch (_ignored) {
      return "[object]";
    }
  }

  function emitConsole(level, args) {
    if (consoleCount >= MAX_CONSOLE) {
      resourceLimit("console", "console entries");
    }
    var parts = [];
    for (var i = 0; i < args.length; i += 1) {
      parts.push(formatValue(args[i]));
    }
    var text = parts.join(" ");
    if (text.length > MAX_CONSOLE_BYTES) {
      text = text.slice(0, MAX_CONSOLE_BYTES);
    }
    consoleCount += 1;
    pushOp({
      kind: "console",
      level: level,
      text: text,
      timestamp_ms: nowMs
    }, text.length + 32);
  }

  // ---------------------------------------------------------------------
  // Timers
  // ---------------------------------------------------------------------

  function setTimeout(callback, delay) {
    if (typeof callback !== "function") {
      throw new TypeError("setTimeout callback must be a function");
    }
    var args = [];
    for (var i = 2; i < arguments.length; i += 1) {
      args.push(arguments[i]);
    }
    var id = nextTimerId;
    nextTimerId += 1;
    if (timerRegistry.size >= MAX_TIMERS) {
      resourceLimit("timers", "scheduled timers");
    }
    var ms = Number(delay);
    if (!(ms > 0) || ms === Infinity) {
      ms = 0;
    } else {
      ms = Math.min(Math.floor(ms), MAX_TIMER_DELAY);
    }
    timerRegistry.set(id, { fn: callback, args: args, repeat: false });
    pushOp({ kind: "timer_add", id: id, delay_ms: ms, repeat: false }, 48);
    return id;
  }

  function setInterval(callback, delay) {
    if (typeof callback !== "function") {
      throw new TypeError("setInterval callback must be a function");
    }
    var args = [];
    for (var i = 2; i < arguments.length; i += 1) {
      args.push(arguments[i]);
    }
    var id = nextTimerId;
    nextTimerId += 1;
    if (timerRegistry.size >= MAX_TIMERS) {
      resourceLimit("timers", "scheduled timers");
    }
    var ms = Number(delay);
    if (!(ms > 0) || ms === Infinity) {
      ms = 1;
    } else {
      ms = Math.min(Math.max(1, Math.floor(ms)), MAX_TIMER_DELAY);
    }
    timerRegistry.set(id, { fn: callback, args: args, repeat: true });
    pushOp({ kind: "timer_add", id: id, delay_ms: ms, repeat: true }, 48);
    return id;
  }

  function clearTimer(id) {
    id = Number(id);
    if (timerRegistry.has(id)) {
      timerRegistry.delete(id);
      pushOp({ kind: "timer_clear", id: id }, 24);
    }
  }

  function clearTimeout(id) {
    clearTimer(id);
  }

  function clearInterval(id) {
    clearTimer(id);
  }

  function requestAnimationFrame(callback) {
    if (typeof callback !== "function") {
      throw new TypeError("requestAnimationFrame callback must be a function");
    }
    if (rafRegistry.size >= MAX_RAF) {
      resourceLimit("raf", "animation-frame callbacks");
    }
    var id = nextRafId;
    nextRafId += 1;
    rafRegistry.set(id, callback);
    pushOp({ kind: "raf_add", id: id }, 24);
    return id;
  }

  function cancelAnimationFrame(id) {
    id = Number(id);
    if (rafRegistry.has(id)) {
      rafRegistry.delete(id);
      pushOp({ kind: "raf_cancel", id: id }, 24);
    }
  }

  // ---------------------------------------------------------------------
  // Events
  // ---------------------------------------------------------------------

  var EVENT_TYPES = [
    "click", "dblclick", "pointerenter", "pointerleave", "pointerdown",
    "pointerup", "pointermove", "focus", "blur", "input", "change",
    "submit", "keydown", "keyup", "animationstart", "animationend",
    "transitionend"
  ];

  function NinoEvent(type, init) {
    if (!(this instanceof NinoEvent)) {
      throw new TypeError("Event must be constructed with new");
    }
    if (type === undefined) {
      throw new TypeError("Event type is required");
    }
    this.type = String(type);
    if (this.type.length === 0) {
      throw new TypeError("Event type must not be empty");
    }
    var options = init || {};
    this.bubbles = !!options.bubbles;
    this.cancelable = !!options.cancelable;
    this.defaultPrevented = false;
    this.target = null;
    this.currentTarget = null;
    this.timeStamp = nowMs;
    this.isTrusted = false;
    this._stop = false;
    this._stopImmediate = false;
  }

  NinoEvent.prototype.preventDefault = function () {
    if (this.cancelable) {
      this.defaultPrevented = true;
    }
  };

  NinoEvent.prototype.stopPropagation = function () {
    this._stop = true;
  };

  NinoEvent.prototype.stopImmediatePropagation = function () {
    this._stop = true;
    this._stopImmediate = true;
  };

  function NinoCustomEvent(type, init) {
    NinoEvent.call(this, type, init);
    var options = init || {};
    this.detail = options.detail === undefined ? null : options.detail;
  }

  NinoCustomEvent.prototype = Object.create(NinoEvent.prototype);
  NinoCustomEvent.prototype.constructor = NinoCustomEvent;

  // ---------------------------------------------------------------------
  // Elements
  // ---------------------------------------------------------------------

  function classListFor(element) {
    if (element._classList) {
      return element._classList;
    }
    var list = {
      add: function () {
        for (var i = 0; i < arguments.length; i += 1) {
          addClass(element, classNameOf(arguments[i]));
        }
      },
      remove: function () {
        for (var i = 0; i < arguments.length; i += 1) {
          removeClass(element, String(arguments[i]));
        }
      },
      toggle: function (name, force) {
        var value = classNameOf(name);
        var present = element._classes.indexOf(value) !== -1;
        if (force === true || (force === undefined && !present)) {
          addClass(element, value);
          return true;
        }
        if (force === false || (force === undefined && present)) {
          removeClass(element, value);
          return false;
        }
        return present;
      },
      contains: function (name) {
        return element._classes.indexOf(String(name)) !== -1;
      },
      item: function (index) {
        return element._classes[index] || null;
      },
      toString: function () {
        return element._classes.join(" ");
      }
    };
    Object.defineProperty(list, "length", {
      enumerable: true,
      get: function () {
        return element._classes.length;
      }
    });
    element._classList = Object.freeze(list);
    return element._classList;
  }

  function syncClassAttribute(element) {
    element._attrs.set("class", element._classes.join(" "));
  }

  function addClass(element, name) {
    if (element._classes.indexOf(name) === -1) {
      if (element._classes.length >= 256) {
        resourceLimit("attribute", "class list");
      }
      element._classes.push(name);
      syncClassAttribute(element);
      pushOp({ kind: "add_class", id: element._id, class: name }, 32 + name.length);
    }
  }

  function removeClass(element, name) {
    var index = element._classes.indexOf(name);
    if (index !== -1) {
      element._classes.splice(index, 1);
      syncClassAttribute(element);
      pushOp({ kind: "remove_class", id: element._id, class: name }, 32 + name.length);
    }
  }

  function setAttribute(element, name, value) {
    var key = String(name).toLowerCase();
    var text = attributeValueOf(value);
    if (!/^[a-z_:][a-z0-9_:.-]*$/.test(key)) {
      throw new TypeError("invalid attribute name: " + key);
    }
    element._attrs.set(key, text);
    if (key === "class") {
      element._classes = text.split(/\s+/).filter(function (part) {
        return part.length > 0;
      });
      if (element._classes.length > 256) {
        resourceLimit("attribute", "class list");
      }
    }
    pushOp({
      kind: "set_attribute",
      id: element._id,
      name: key,
      value: text
    }, 48 + key.length + text.length);
  }

  function removeAttribute(element, name) {
    var key = String(name).toLowerCase();
    element._attrs.delete(key);
    if (key === "class") {
      element._classes = [];
    }
    pushOp({ kind: "remove_attribute", id: element._id, name: key }, 48 + key.length);
  }

  function kebabCase(name) {
    var text = String(name);
    if (text.indexOf("-") !== -1) {
      return text.toLowerCase();
    }
    return text.replace(/[A-Z]/g, function (letter) {
      return "-" + letter.toLowerCase();
    });
  }

  function setStyleValue(element, property, value) {
    var key = kebabCase(property);
    if (!/^-?[a-z][a-z0-9-]*$/.test(key)) {
      throw new TypeError("invalid style property: " + key);
    }
    if (value === null || value === undefined || value === "") {
      if (element._styles.has(key)) {
        element._styles.delete(key);
        pushOp({ kind: "remove_style", id: element._id, property: key }, 48 + key.length);
      }
      return;
    }
    var text = attributeValueOf(value);
    element._styles.set(key, text);
    pushOp({
      kind: "set_style",
      id: element._id,
      property: key,
      value: text
    }, 48 + key.length + text.length);
  }

  function styleFor(element) {
    if (element._style) {
      return element._style;
    }
    var target = {
      setProperty: function (name, value) {
        setStyleValue(element, name, value);
      },
      removeProperty: function (name) {
        var key = kebabCase(name);
        var previous = element._styles.get(key);
        setStyleValue(element, key, null);
        return previous === undefined ? "" : previous;
      },
      getPropertyValue: function (name) {
        var key = kebabCase(name);
        var value = element._styles.get(key);
        return value === undefined ? "" : value;
      }
    };
    Object.defineProperty(target, "cssText", {
      enumerable: true,
      get: function () {
        var parts = [];
        element._styles.forEach(function (value, key) {
          parts.push(key + ": " + value + ";");
        });
        return parts.join(" ");
      },
      set: function (value) {
        var keys = [];
        element._styles.forEach(function (_value, key) {
          keys.push(key);
        });
        for (var i = 0; i < keys.length; i += 1) {
          setStyleValue(element, keys[i], null);
        }
        var declarations = String(value).split(";");
        for (var j = 0; j < declarations.length; j += 1) {
          var declaration = declarations[j].trim();
          if (declaration.length === 0) {
            continue;
          }
          var colon = declaration.indexOf(":");
          if (colon === -1) {
            throw new TypeError("invalid cssText declaration: " + declaration);
          }
          setStyleValue(
            element,
            declaration.slice(0, colon).trim(),
            declaration.slice(colon + 1).trim()
          );
        }
      }
    });

    var proxy = new Proxy(target, {
      get: function (object, property) {
        if (typeof property !== "string") {
          return object[property];
        }
        if (property in object) {
          return object[property];
        }
        var value = element._styles.get(kebabCase(property));
        return value === undefined ? "" : value;
      },
      set: function (object, property, value) {
        if (typeof property !== "string") {
          return false;
        }
        if (property === "cssText") {
          object.cssText = value;
          return true;
        }
        if (property in object) {
          return false;
        }
        setStyleValue(element, property, value);
        return true;
      }
    });
    element._style = proxy;
    return element._style;
  }

  function addListener(element, type, listener, options) {
    if (listener === null || listener === undefined) {
      return;
    }
    if (typeof listener !== "function" && typeof listener !== "object") {
      throw new TypeError("event listener must be a function or object");
    }
    var eventType = String(type);
    if (eventType.length === 0) {
      throw new TypeError("event type must not be empty");
    }
    var list = element._listeners.get(eventType);
    if (!list) {
      list = [];
      element._listeners.set(eventType, list);
    }
    for (var i = 0; i < list.length; i += 1) {
      if (list[i].listener === listener) {
        return;
      }
    }
    if (list.length >= MAX_EVENTS) {
      resourceLimit("events", "event listeners");
    }
    list.push({ listener: listener, once: !!(options && options.once) });
  }

  function removeListener(element, type, listener) {
    var list = element._listeners.get(String(type));
    if (!list) {
      return;
    }
    for (var i = 0; i < list.length; i += 1) {
      if (list[i].listener === listener) {
        list.splice(i, 1);
        return;
      }
    }
  }

  function invokeListeners(element, event) {
    var list = element._listeners.get(event.type);
    var count = 0;
    if (list) {
      var snapshot = list.slice();
      for (var i = 0; i < snapshot.length; i += 1) {
        var entry = snapshot[i];
        if (entry.once) {
          var index = list.indexOf(entry);
          if (index !== -1) {
            list.splice(index, 1);
          }
        }
        if (typeof entry.listener === "function") {
          entry.listener.call(element, event);
        } else if (typeof entry.listener.handleEvent === "function") {
          entry.listener.handleEvent(event);
        }
        count += 1;
        if (event._stopImmediate) {
          break;
        }
      }
    }
    var inline = element._inline.get(event.type);
    if (typeof inline === "function" && !event._stopImmediate) {
      inline.call(element, event);
      count += 1;
    }
    return count;
  }

  function NinoElement(node) {
    this._id = String(node.id);
    this._tag = String(node.tag).toLowerCase();
    this._text = typeof node.text === "string" ? node.text : "";
    this._parent = node.parent === null || node.parent === undefined ? null : String(node.parent);
    this._attrs = new Map();
    this._styles = new Map();
    this._classes = [];
    this._listeners = new Map();
    this._inline = new Map();
    this._classList = null;
    this._style = null;

    var attributes = node.attributes || {};
    for (var key in attributes) {
      if (Object.prototype.hasOwnProperty.call(attributes, key)) {
        this._attrs.set(String(key).toLowerCase(), String(attributes[key]));
      }
    }
    var styles = node.styles || {};
    for (var styleKey in styles) {
      if (Object.prototype.hasOwnProperty.call(styles, styleKey)) {
        this._styles.set(String(styleKey).toLowerCase(), String(styles[styleKey]));
      }
    }
    if (node.classes && node.classes.length) {
      for (var i = 0; i < node.classes.length; i += 1) {
        this._classes.push(String(node.classes[i]));
      }
    } else {
      var classAttribute = this._attrs.get("class");
      if (classAttribute) {
        this._classes = classAttribute.split(/\s+/).filter(function (part) {
          return part.length > 0;
        });
      }
    }
  }

  Object.defineProperties(NinoElement.prototype, {
    id: {
      enumerable: true,
      get: function () {
        var value = this._attrs.get("id");
        return value === undefined ? this._id : value;
      },
      set: function (value) {
        setAttribute(this, "id", value);
      }
    },
    className: {
      enumerable: true,
      get: function () {
        return this._classes.join(" ");
      },
      set: function (value) {
        var next = String(value).split(/\s+/).filter(function (part) {
          return part.length > 0;
        });
        var previous = this._classes.slice();
        for (var i = 0; i < previous.length; i += 1) {
          removeClass(this, previous[i]);
        }
        for (var j = 0; j < next.length; j += 1) {
          addClass(this, classNameOf(next[j]));
        }
      }
    },
    classList: {
      enumerable: true,
      get: function () {
        return classListFor(this);
      }
    },
    textContent: {
      enumerable: true,
      get: function () {
        return this._text;
      },
      set: function (value) {
        this._text = textOf(value);
        pushOp({
          kind: "set_text",
          id: this._id,
          text: this._text
        }, 32 + this._text.length);
      }
    },
    innerText: {
      enumerable: true,
      get: function () {
        return this._text;
      },
      set: function (value) {
        this.textContent = value;
      }
    },
    style: {
      enumerable: true,
      get: function () {
        return styleFor(this);
      }
    },
    tagName: {
      enumerable: true,
      get: function () {
        return this._tag.toUpperCase();
      }
    },
    localName: {
      enumerable: true,
      get: function () {
        return this._tag;
      }
    },
    nodeName: {
      enumerable: true,
      get: function () {
        return this._tag.toUpperCase();
      }
    },
    parentElement: {
      enumerable: true,
      get: function () {
        if (this._parent === null) {
          return null;
        }
        return nodesById.get(this._parent) || null;
      }
    },
    children: {
      enumerable: true,
      get: function () {
        var out = [];
        for (var i = 0; i < documentOrder.length; i += 1) {
          var child = documentOrder[i];
          if (child._parent === this._id) {
            out.push(child);
          }
        }
        return out;
      }
    },
    childNodes: {
      enumerable: true,
      get: function () {
        return this.children;
      }
    },
    firstElementChild: {
      enumerable: true,
      get: function () {
        var children = this.children;
        return children.length ? children[0] : null;
      }
    }
  });

  NinoElement.prototype.getAttribute = function (name) {
    var value = this._attrs.get(String(name).toLowerCase());
    return value === undefined ? null : value;
  };

  NinoElement.prototype.hasAttribute = function (name) {
    return this._attrs.has(String(name).toLowerCase());
  };

  NinoElement.prototype.setAttribute = function (name, value) {
    setAttribute(this, name, value);
  };

  NinoElement.prototype.removeAttribute = function (name) {
    removeAttribute(this, name);
  };

  NinoElement.prototype.toggleAttribute = function (name, force) {
    var key = String(name).toLowerCase();
    var present = this._attrs.has(key);
    if (force === true || (force === undefined && !present)) {
      setAttribute(this, key, "");
      return true;
    }
    if (force === false || (force === undefined && present)) {
      removeAttribute(this, key);
      return false;
    }
    return present;
  };

  NinoElement.prototype.addEventListener = function (type, listener, options) {
    addListener(this, type, listener, options);
  };

  NinoElement.prototype.removeEventListener = function (type, listener) {
    removeListener(this, type, listener);
  };

  NinoElement.prototype.dispatchEvent = function (event) {
    if (!(event instanceof NinoEvent)) {
      throw new TypeError("dispatchEvent requires an Event instance");
    }
    event.target = this;
    event.currentTarget = this;
    event.timeStamp = nowMs;
    invokeListeners(this, event);
    return !event.defaultPrevented;
  };

  NinoElement.prototype.matches = function (selector) {
    var compound = parseCompound(String(selector).trim());
    return matchesCompound(this, compound);
  };

  for (var eventIndex = 0; eventIndex < EVENT_TYPES.length; eventIndex += 1) {
    (function (type) {
      Object.defineProperty(NinoElement.prototype, "on" + type, {
        enumerable: true,
        get: function () {
          var handler = this._inline.get(type);
          return handler === undefined ? null : handler;
        },
        set: function (handler) {
          if (typeof handler === "function") {
            this._inline.set(type, handler);
          } else {
            this._inline.delete(type);
          }
        }
      });
    })(EVENT_TYPES[eventIndex]);
  }

  // ---------------------------------------------------------------------
  // Selectors (documented subset: *, tag, #id, .class, [attr], [attr=value],
  // compound selectors, comma groups, and descendant combinators)
  // ---------------------------------------------------------------------

  function parseCompound(text) {
    if (text.length === 0) {
      throw new TypeError("empty selector");
    }
    if (text === "*") {
      return { tag: null, id: null, classes: [], attributes: [] };
    }
    var pieces = /^([A-Za-z][A-Za-z0-9_-]*|\*)?((?:[#.][A-Za-z0-9_:-]+|\[[^\]]+\])*)$/.exec(text);
    if (!pieces) {
      throw new TypeError("unsupported selector: " + text);
    }
    var compound = {
      tag: pieces[1] && pieces[1] !== "*" ? pieces[1].toLowerCase() : null,
      id: null,
      classes: [],
      attributes: []
    };
    var rest = pieces[2] || "";
    while (rest.length) {
      var marker = rest.charAt(0);
      rest = rest.slice(1);
      if (marker === "#" || marker === ".") {
        var end = rest.search(/[#.\[]/);
        if (end === -1) {
          end = rest.length;
        }
        var value = rest.slice(0, end);
        rest = rest.slice(end);
        if (value.length === 0) {
          throw new TypeError("invalid selector");
        }
        if (marker === "#") {
          if (compound.id !== null) {
            throw new TypeError("invalid selector: duplicate id");
          }
          compound.id = value;
        } else {
          compound.classes.push(value);
        }
      } else if (marker === "[") {
        var close = rest.indexOf("]");
        if (close === -1) {
          throw new TypeError("invalid attribute selector");
        }
        var body = rest.slice(0, close).trim();
        rest = rest.slice(close + 1);
        var equals = body.indexOf("=");
        if (equals === -1) {
          compound.attributes.push({ name: body.toLowerCase(), value: null });
        } else {
          var name = body.slice(0, equals).trim().toLowerCase();
          var attrValue = body.slice(equals + 1).trim();
          if (
            (attrValue.charAt(0) === '"' && attrValue.charAt(attrValue.length - 1) === '"') ||
            (attrValue.charAt(0) === "'" && attrValue.charAt(attrValue.length - 1) === "'")
          ) {
            attrValue = attrValue.slice(1, -1);
          }
          compound.attributes.push({ name: name, value: attrValue });
        }
      } else {
        throw new TypeError("unsupported selector: " + text);
      }
    }
    return compound;
  }

  function matchesCompound(element, compound) {
    if (compound.tag !== null && element._tag !== compound.tag) {
      return false;
    }
    if (compound.id !== null) {
      var id = element._attrs.get("id") || element._id;
      if (id !== compound.id) {
        return false;
      }
    }
    for (var i = 0; i < compound.classes.length; i += 1) {
      if (element._classes.indexOf(compound.classes[i]) === -1) {
        return false;
      }
    }
    for (var j = 0; j < compound.attributes.length; j += 1) {
      var attribute = compound.attributes[j];
      var current = element._attrs.get(attribute.name);
      if (current === undefined) {
        return false;
      }
      if (attribute.value !== null && current !== attribute.value) {
        return false;
      }
    }
    return true;
  }

  function querySelectorAll(selector) {
    var text = String(selector);
    if (text.indexOf(">") !== -1 || text.indexOf("+") !== -1 || text.indexOf("~") !== -1) {
      throw new TypeError("unsupported selector combinator: " + text);
    }
    var groups = text.split(",");
    var out = [];
    for (var g = 0; g < groups.length; g += 1) {
      var group = groups[g].trim();
      if (group.length === 0) {
        throw new TypeError("empty selector");
      }
      var parts = group.split(/\s+/);
      var compounds = [];
      for (var p = 0; p < parts.length; p += 1) {
        compounds.push(parseCompound(parts[p]));
      }
      for (var i = 0; i < documentOrder.length; i += 1) {
        var element = documentOrder[i];
        if (!matchesCompound(element, compounds[compounds.length - 1])) {
          continue;
        }
        var cursor = element._parent === null ? null : nodesById.get(element._parent);
        var matched = true;
        for (var c = compounds.length - 2; c >= 0; c -= 1) {
          var found = false;
          while (cursor) {
            if (matchesCompound(cursor, compounds[c])) {
              found = true;
              cursor = cursor._parent === null ? null : nodesById.get(cursor._parent);
              break;
            }
            cursor = cursor._parent === null ? null : nodesById.get(cursor._parent);
          }
          if (!found) {
            matched = false;
            break;
          }
        }
        if (matched && out.indexOf(element) === -1) {
          out.push(element);
        }
      }
    }
    return out;
  }

  // ---------------------------------------------------------------------
  // Document
  // ---------------------------------------------------------------------

  function getElementById(id) {
    var key = String(id);
    var direct = nodesById.get(key);
    var directId = direct ? (direct._attrs.get("id") || direct._id) : null;
    if (direct && directId === key) {
      return direct;
    }
    for (var i = 0; i < documentOrder.length; i += 1) {
      var element = documentOrder[i];
      if ((element._attrs.get("id") || element._id) === key) {
        return element;
      }
    }
    return null;
  }

  function elementsByClassName(name) {
    var token = String(name);
    var out = [];
    for (var i = 0; i < documentOrder.length; i += 1) {
      if (documentOrder[i]._classes.indexOf(token) !== -1) {
        out.push(documentOrder[i]);
      }
    }
    return out;
  }

  function elementsByTagName(tag) {
    var token = String(tag).toLowerCase();
    var out = [];
    for (var i = 0; i < documentOrder.length; i += 1) {
      if (token === "*" || documentOrder[i]._tag === token) {
        out.push(documentOrder[i]);
      }
    }
    return out;
  }

  var document = {
    getElementById: getElementById,
    querySelector: function (selector) {
      var matches = querySelectorAll(selector);
      return matches.length ? matches[0] : null;
    },
    querySelectorAll: function (selector) {
      return querySelectorAll(selector);
    },
    getElementsByClassName: elementsByClassName,
    getElementsByTagName: elementsByTagName,
    addEventListener: function (type, listener, options) {
      var eventType = String(type);
      var list = documentListeners.get(eventType);
      if (!list) {
        list = [];
        documentListeners.set(eventType, list);
      }
      for (var i = 0; i < list.length; i += 1) {
        if (list[i].listener === listener) {
          return;
        }
      }
      if (list.length >= MAX_EVENTS) {
        resourceLimit("events", "document listeners");
      }
      list.push({ listener: listener, once: !!(options && options.once) });
    },
    removeEventListener: function (type, listener) {
      var list = documentListeners.get(String(type));
      if (!list) {
        return;
      }
      for (var i = 0; i < list.length; i += 1) {
        if (list[i].listener === listener) {
          list.splice(i, 1);
          return;
        }
      }
    },
    dispatchEvent: function (event) {
      if (!(event instanceof NinoEvent)) {
        throw new TypeError("dispatchEvent requires an Event instance");
      }
      event.target = document;
      event.currentTarget = document;
      var list = documentListeners.get(event.type);
      if (list) {
        var snapshot = list.slice();
        for (var i = 0; i < snapshot.length; i += 1) {
          var entry = snapshot[i];
          if (entry.once) {
            var index = list.indexOf(entry);
            if (index !== -1) {
              list.splice(index, 1);
            }
          }
          entry.listener.call(document, event);
          if (event._stopImmediate) {
            break;
          }
        }
      }
      return !event.defaultPrevented;
    },
    readyState: "complete",
    nodeType: 9
  };

  Object.defineProperty(document, "documentElement", {
    enumerable: true,
    get: function () {
      for (var i = 0; i < documentOrder.length; i += 1) {
        if (documentOrder[i]._tag === "html") {
          return documentOrder[i];
        }
      }
      return documentOrder.length ? documentOrder[0] : null;
    }
  });

  Object.defineProperty(document, "body", {
    enumerable: true,
    get: function () {
      for (var i = 0; i < documentOrder.length; i += 1) {
        if (documentOrder[i]._tag === "body") {
          return documentOrder[i];
        }
      }
      return null;
    }
  });

  Object.defineProperty(document, "head", {
    enumerable: true,
    get: function () {
      for (var i = 0; i < documentOrder.length; i += 1) {
        if (documentOrder[i]._tag === "head") {
          return documentOrder[i];
        }
      }
      return null;
    }
  });

  // ---------------------------------------------------------------------
  // Public API
  // ---------------------------------------------------------------------

  var consoleObject = {
    log: function () {
      emitConsole("log", arguments);
    },
    info: function () {
      emitConsole("info", arguments);
    },
    warn: function () {
      emitConsole("warn", arguments);
    },
    error: function () {
      emitConsole("error", arguments);
    },
    debug: function () {
      emitConsole("debug", arguments);
    },
    trace: function () {
      emitConsole("trace", arguments);
    }
  };

  var ninocut = {
    now: now,
    random: random,
    requestRedraw: function () {
      pushOp({ kind: "redraw" }, 8);
    }
  };
  Object.defineProperty(ninocut, "version", {
    enumerable: true,
    get: function () {
      return version;
    }
  });

  Math.random = random;
  Object.defineProperty(Math, "random", {
    value: random,
    writable: false,
    enumerable: false,
    configurable: false
  });

  Object.defineProperty(globalThis, "window", {
    value: globalThis,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "document", {
    value: document,
    writable: false,
    enumerable: true,
    configurable: false
  });
  Object.defineProperty(globalThis, "console", {
    value: consoleObject,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "ninocut", {
    value: Object.freeze(ninocut),
    writable: false,
    enumerable: true,
    configurable: false
  });
  Object.defineProperty(globalThis, "setTimeout", {
    value: setTimeout,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "clearTimeout", {
    value: clearTimeout,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "setInterval", {
    value: setInterval,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "clearInterval", {
    value: clearInterval,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "requestAnimationFrame", {
    value: requestAnimationFrame,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "cancelAnimationFrame", {
    value: cancelAnimationFrame,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "Event", {
    value: NinoEvent,
    writable: false,
    enumerable: false,
    configurable: false
  });
  Object.defineProperty(globalThis, "CustomEvent", {
    value: NinoCustomEvent,
    writable: false,
    enumerable: false,
    configurable: false
  });

  function NinoDate() {
    if (!(this instanceof NinoDate)) {
      return new nativeDate(nowMs).toString();
    }
    var args = arguments.length === 0 ? [nowMs] : Array.prototype.slice.call(arguments);
    return Reflect.construct(nativeDate, args);
  }
  NinoDate.prototype = nativeDate.prototype;
  Object.defineProperty(nativeDate.prototype, "constructor", {
    value: NinoDate,
    writable: true,
    enumerable: false,
    configurable: true
  });
  Object.defineProperty(NinoDate, "now", {
    value: function () {
      return nowMs;
    }
  });
  Object.defineProperty(NinoDate, "parse", { value: nativeDate.parse });
  Object.defineProperty(NinoDate, "UTC", { value: nativeDate.UTC });
  Object.defineProperty(globalThis, "Date", {
    value: NinoDate,
    writable: false,
    enumerable: false,
    configurable: false
  });

  var performanceObject = {
    now: function () {
      return nowMs;
    }
  };
  Object.defineProperty(performanceObject, "timeOrigin", {
    enumerable: true,
    get: function () {
      return startTimeMs;
    }
  });
  Object.freeze(performanceObject);
  Object.defineProperty(globalThis, "performance", {
    value: performanceObject,
    writable: false,
    enumerable: false,
    configurable: false
  });

  // Remove engine builtins that either block on wall-clock time or make
  // garbage-collector timing observable. They are not part of the documented
  // subset and must not introduce nondeterminism into render scripts.
  var removedGlobals = [
    "Atomics", "SharedArrayBuffer", "WeakRef", "FinalizationRegistry",
    "WebAssembly", "Intl"
  ];
  for (var removed = 0; removed < removedGlobals.length; removed += 1) {
    try {
      delete globalThis[removedGlobals[removed]];
    } catch (_ignored) {
      // Deletion can be refused by an engine build. Even then these builtins
      // grant no filesystem, network, or process authority.
    }
  }

  // ---------------------------------------------------------------------
  // Internal bridge consumed by the Rust runtime
  // ---------------------------------------------------------------------

  function install(snapshotJson, configJson) {
    if (installed) {
      throw new Error("NinoCut document is already installed");
    }
    var snapshot = JSON.parse(snapshotJson);
    var config = JSON.parse(configJson);

    version = String(config.version || "0.0.0");
    startTimeMs = Number(config.start_time_ms) || 0;
    nowMs = startTimeMs;
    rngState = seedFromString(config.seed === undefined ? "0" : config.seed);
    MAX_OPS = Number(config.max_ops) || MAX_OPS;
    MAX_CONSOLE = Number(config.max_console) || MAX_CONSOLE;
    MAX_CONSOLE_BYTES = Number(config.max_console_bytes) || MAX_CONSOLE_BYTES;
    MAX_TEXT = Number(config.max_text) || MAX_TEXT;
    MAX_ATTR = Number(config.max_attr) || MAX_ATTR;
    MAX_CLASS = Number(config.max_class) || MAX_CLASS;
    MAX_NODES = Number(config.max_nodes) || MAX_NODES;
    MAX_TIMERS = Number(config.max_timers) || MAX_TIMERS;
    MAX_TIMER_DELAY = Number(config.max_timer_delay) || MAX_TIMER_DELAY;
    MAX_RAF = Number(config.max_raf) || MAX_RAF;
    MAX_EVENTS = Number(config.max_events) || MAX_EVENTS;
    MAX_OUTPUT = Number(config.max_output) || MAX_OUTPUT;

    var nodes = snapshot.nodes || [];
    if (nodes.length > MAX_NODES) {
      resourceLimit("nodes", "host document elements");
    }
    for (var i = 0; i < nodes.length; i += 1) {
      var element = new NinoElement(nodes[i]);
      if (nodesById.has(element._id)) {
        throw new Error("duplicate element id: " + element._id);
      }
      nodesById.set(element._id, element);
      documentOrder.push(element);
    }
    for (var j = 0; j < documentOrder.length; j += 1) {
      var parentId = documentOrder[j]._parent;
      if (parentId !== null && !nodesById.has(parentId)) {
        throw new Error("missing parent element: " + parentId);
      }
    }
    installed = true;
  }

  function drain() {
    var text = JSON.stringify(ops);
    ops = [];
    opsBytes = 0;
    consoleCount = 0;
    return text;
  }

  function takeLimitHit() {
    var value = limitHit;
    limitHit = null;
    return value === null ? "" : value;
  }

  function setNow(value) {
    var next = Number(value);
    if (!isFinite(next) || next < 0) {
      throw new Error("invalid virtual time");
    }
    nowMs = next;
  }

  function invokeTimeout(id) {
    var entry = timerRegistry.get(id);
    if (!entry) {
      return false;
    }
    timerRegistry.delete(id);
    entry.fn.apply(undefined, entry.args);
    return true;
  }

  function invokeInterval(id) {
    var entry = timerRegistry.get(id);
    if (!entry) {
      return false;
    }
    entry.fn.apply(undefined, entry.args);
    return true;
  }

  function invokeRaf(id, timestamp) {
    var callback = rafRegistry.get(id);
    if (!callback) {
      return false;
    }
    rafRegistry.delete(id);
    callback.call(undefined, timestamp);
    return true;
  }

  function dispatch(nodeId, type) {
    var element = nodesById.get(String(nodeId));
    if (!element) {
      return 0;
    }
    var event = new NinoEvent(String(type), { bubbles: false, cancelable: true });
    event.isTrusted = true;
    event.target = element;
    event.currentTarget = element;
    event.timeStamp = nowMs;
    return invokeListeners(element, event);
  }

  var internal = {
    install: install,
    setNow: setNow,
    drain: drain,
    limitHit: takeLimitHit,
    invokeTimeout: invokeTimeout,
    invokeInterval: invokeInterval,
    invokeRaf: invokeRaf,
    dispatch: dispatch
  };

  Object.freeze(internal);
  Object.defineProperty(globalThis, "__ninocut_internal", {
    value: internal,
    writable: false,
    enumerable: false,
    configurable: false
  });
})();