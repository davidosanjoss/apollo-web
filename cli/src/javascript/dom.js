// Web platform adapter. Scripts see `window`, `document` and the usual Web
// APIs; every one of them is written here on top of the small set of native
// functions in `native`, which edit the Rust DOM, schedule timers and queue
// requests for the browser process. Nothing here reaches files or sockets.
((native, config) => {
    "use strict";
    const global = globalThis;
    // Pages may replace `Promise` with a polyfill that schedules through
    // `queueMicrotask`; the adapter keeps the native one for its own jobs.
    const NativePromise = Promise;
    const microtask = (callback) => { NativePromise.resolve().then(callback); };
    const HANDLE = Symbol("handle");
    const wrappers = new Map();
    const comments = new Map();
    const fragments = new Set();
    const listenerMaps = new WeakMap();
    const started = new Set();
    const errors = [];
    let currentScript = null;
    let activeElement = null;
    let readyState = "loading";
    let scrollY = 0;
    let viewportWidth = config.width;
    let viewportHeight = config.height;

    function report(error) {
        const message = error && error.stack ? `${error}\n${error.stack}` : String(error);
        native.effect("error", message.slice(0, 2000));
        try {
            const event = new ErrorEvent("error", { message: String(error && error.message || error), error });
            dispatchOn(window, event, [window]);
        } catch (_) {}
    }

    function guard(callback, self, args) {
        try {
            return Reflect.apply(callback, self, args);
        } catch (error) {
            report(error);
        }
    }

    // DOMException, as scripts expect it.
    class DOMException extends Error {
        constructor(message = "", name = "Error") {
            super(message);
            this.name = name;
        }
        get code() { return 0; }
    }

    // ---------------------------------------------------------------- events

    class Event {
        constructor(type, init = {}) {
            if (arguments.length === 0) throw new TypeError("Event requer um tipo.");
            this.type = String(type);
            this.bubbles = Boolean(init.bubbles);
            this.cancelable = Boolean(init.cancelable);
            this.composed = Boolean(init.composed);
            this.defaultPrevented = false;
            this.target = null;
            this.currentTarget = null;
            this.eventPhase = 0;
            this.isTrusted = false;
            this.timeStamp = performance.now();
            this._stop = false;
            this._stopNow = false;
            this._path = [];
        }
        preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
        stopPropagation() { this._stop = true; }
        stopImmediatePropagation() { this._stop = true; this._stopNow = true; }
        composedPath() { return this._path.slice(); }
        get srcElement() { return this.target; }
        get returnValue() { return !this.defaultPrevented; }
        set returnValue(value) { if (!value) this.preventDefault(); }
        get cancelBubble() { return this._stop; }
        set cancelBubble(value) { if (value) this._stop = true; }
        initEvent(type, bubbles, cancelable) {
            this.type = String(type);
            this.bubbles = Boolean(bubbles);
            this.cancelable = Boolean(cancelable);
        }
    }
    Event.NONE = 0; Event.CAPTURING_PHASE = 1; Event.AT_TARGET = 2; Event.BUBBLING_PHASE = 3;
    class CustomEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.detail = init.detail ?? null; }
        initCustomEvent(type, bubbles, cancelable, detail) { this.initEvent(type, bubbles, cancelable); this.detail = detail; }
    }
    class UIEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.detail = init.detail ?? 0; this.view = init.view ?? null; }
    }
    class MouseEvent extends UIEvent {
        constructor(type, init = {}) {
            super(type, init);
            for (const key of ["clientX", "clientY", "screenX", "screenY", "pageX", "pageY", "offsetX", "offsetY", "button", "buttons", "movementX", "movementY"]) {
                this[key] = Number(init[key] ?? 0);
            }
            for (const key of ["altKey", "ctrlKey", "metaKey", "shiftKey"]) this[key] = Boolean(init[key]);
            this.relatedTarget = init.relatedTarget ?? null;
            this.x = this.clientX;
            this.y = this.clientY;
        }
        getModifierState() { return false; }
    }
    class PointerEvent extends MouseEvent {
        constructor(type, init = {}) { super(type, init); this.pointerId = 1; this.pointerType = "mouse"; this.isPrimary = true; }
    }
    class FocusEvent extends UIEvent {
        constructor(type, init = {}) { super(type, init); this.relatedTarget = init.relatedTarget ?? null; }
    }
    class KeyboardEvent extends UIEvent {
        constructor(type, init = {}) {
            super(type, init);
            this.key = String(init.key ?? "");
            this.code = String(init.code ?? "");
            this.keyCode = Number(init.keyCode ?? 0);
            this.which = Number(init.which ?? this.keyCode);
            this.charCode = Number(init.charCode ?? 0);
            this.location = Number(init.location ?? 0);
            this.isComposing = Boolean(init.isComposing);
            for (const key of ["altKey", "ctrlKey", "metaKey", "shiftKey", "repeat"]) this[key] = Boolean(init[key]);
        }
        getModifierState() { return false; }
    }
    class WheelEvent extends MouseEvent {}
    class TouchEvent extends UIEvent {}
    class InputEvent extends UIEvent {
        constructor(type, init = {}) {
            super(type, init);
            this.data = init.data ?? null;
            this.inputType = String(init.inputType ?? "");
            this.isComposing = Boolean(init.isComposing);
        }
    }
    class SubmitEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.submitter = init.submitter ?? null;
        }
    }
    class ProgressEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.lengthComputable = Boolean(init.lengthComputable);
            this.loaded = Number(init.loaded ?? 0);
            this.total = Number(init.total ?? 0);
        }
    }
    class ErrorEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.message = init.message ?? "";
            this.error = init.error ?? null;
            this.filename = init.filename ?? "";
            this.lineno = 0;
            this.colno = 0;
        }
    }
    class PopStateEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.state = init.state ?? null; }
    }
    class HashChangeEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.oldURL = init.oldURL ?? ""; this.newURL = init.newURL ?? ""; }
    }
    class MessageEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.data = init.data ?? null; this.origin = init.origin ?? ""; this.source = init.source ?? null; this.ports = []; }
    }
    class StorageEvent extends Event {}
    class PromiseRejectionEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.promise = init.promise; this.reason = init.reason; }
    }
    class PageTransitionEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.persisted = false; }
    }

    // Called without a receiver, as `const add = addEventListener; add(...)`
    // does, the methods act on the window, like the global object's own.
    function receiver(target) {
        if (target == null) return global;
        if (typeof target !== "object" && typeof target !== "function") throw new TypeError("EventTarget inválido.");
        return target;
    }

    function listenersOf(target, create) {
        let map = listenerMaps.get(target);
        if (!map && create) {
            map = new Map();
            listenerMaps.set(target, map);
        }
        return map;
    }

    class EventTarget {
        addEventListener(type, listener, options) {
            if (listener == null || (typeof listener !== "function" && typeof listener.handleEvent !== "function")) return;
            const capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
            const once = Boolean(options && typeof options === "object" && options.once);
            const signal = options && typeof options === "object" ? options.signal : undefined;
            if (signal && signal.aborted) return;
            const target = receiver(this);
            const map = listenersOf(target, true);
            const key = String(type);
            const list = map.get(key) ?? [];
            if (list.some((entry) => entry.listener === listener && entry.capture === capture)) return;
            if (list.length >= 1024) return;
            const entry = { listener, capture, once, removed: false };
            list.push(entry);
            map.set(key, list);
            if (signal) signal.addEventListener("abort", () => target.removeEventListener(type, listener, { capture }));
        }
        removeEventListener(type, listener, options) {
            const capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
            const map = listenersOf(receiver(this), false);
            const list = map?.get(String(type));
            if (!list) return;
            const index = list.findIndex((entry) => entry.listener === listener && entry.capture === capture);
            if (index >= 0) {
                list[index].removed = true;
                list.splice(index, 1);
            }
        }
        dispatchEvent(event) {
            if (!(event instanceof Event)) throw new TypeError("dispatchEvent requer um Event.");
            const target = receiver(this);
            return dispatchOn(target, event, pathOf(target));
        }
    }

    function pathOf(target) {
        const path = [target];
        if (target instanceof Node) {
            let parent = target.parentNode;
            while (parent) {
                path.push(parent);
                parent = parent.parentNode;
            }
            if (path[path.length - 1] === document) path.push(window);
        }
        return path;
    }

    function invoke(target, event, capture) {
        const list = listenersOf(target, false)?.get(event.type);
        if (list) {
            for (const entry of list.slice()) {
                if (entry.removed || entry.capture !== capture && event.eventPhase !== 2) continue;
                if (entry.once) target.removeEventListener(event.type, entry.listener, { capture: entry.capture });
                const listener = entry.listener;
                if (typeof listener === "function") guard(listener, target, [event]);
                else guard(listener.handleEvent, listener, [event]);
                if (event._stopNow) return;
            }
        }
        if (!capture || event.eventPhase === 2) {
            const handler = handlerOf(target, event.type);
            if (typeof handler === "function") {
                const result = guard(handler, target, [event]);
                if (result === false) event.preventDefault();
            }
        }
    }

    function dispatchOn(target, event, path) {
        event.target = target;
        event._path = path;
        event._stop = false;
        event._stopNow = false;
        for (let index = path.length - 1; index > 0 && !event._stop; index--) {
            event.eventPhase = 1;
            event.currentTarget = path[index];
            invoke(path[index], event, true);
        }
        if (!event._stop) {
            event.eventPhase = 2;
            event.currentTarget = target;
            invoke(target, event, true);
        }
        if (event.bubbles) {
            for (let index = 1; index < path.length && !event._stop; index++) {
                event.eventPhase = 3;
                event.currentTarget = path[index];
                invoke(path[index], event, false);
            }
        }
        event.eventPhase = 0;
        event.currentTarget = null;
        return !event.defaultPrevented;
    }

    // `onclick` properties, and `onclick="..."` attributes compiled on use.
    const handlerProperties = new WeakMap();
    const compiled = new Map();
    function handlerOf(target, type) {
        const own = handlerProperties.get(target)?.get(type);
        if (own !== undefined) return own;
        if (target instanceof Element) {
            const source = native.attr(target[HANDLE], "on" + type);
            if (source) {
                const key = target[HANDLE] + ":" + type + ":" + source;
                if (!compiled.has(key)) {
                    try { compiled.set(key, new Function("event", source)); }
                    catch (error) { report(error); compiled.set(key, null); }
                }
                return compiled.get(key);
            }
        }
        return undefined;
    }
    const handlerNames = ["abort", "blur", "change", "click", "contextmenu", "dblclick", "error", "focus", "input",
        "keydown", "keypress", "keyup", "load", "mousedown", "mouseenter", "mouseleave", "mousemove", "mouseout",
        "mouseover", "mouseup", "pointerdown", "pointerup", "reset", "resize", "scroll", "submit", "touchstart",
        "touchend", "transitionend", "animationend", "wheel", "readystatechange", "beforeunload", "unload",
        "pagehide", "pageshow", "popstate", "hashchange", "message", "online", "offline", "visibilitychange",
        "DOMContentLoaded", "loadend", "loadstart", "progress", "timeout"];
    // Dispatches `event` and runs the `on<type>` property once: dispatch
    // already runs it for the names above, so only other types are called
    // here, such as WebSocket's open and close.
    const handlerTypes = new Set(handlerNames);
    function deliver(target, event) {
        target.dispatchEvent(event);
        if (handlerTypes.has(event.type)) return;
        const handler = target["on" + event.type];
        if (typeof handler === "function") guard(handler, target, [event]);
    }
    function defineHandlers(prototype) {
        for (const name of handlerNames) {
            Object.defineProperty(prototype, "on" + name.toLowerCase(), {
                configurable: true,
                get() { return handlerProperties.get(this)?.get(name) ?? null; },
                set(value) {
                    let map = handlerProperties.get(this);
                    if (!map) { map = new Map(); handlerProperties.set(this, map); }
                    map.set(name, typeof value === "function" ? value : null);
                },
            });
        }
    }
    defineHandlers(EventTarget.prototype);

    // ----------------------------------------------------- mutation records

    const observers = new Set();
    let mutationQueued = false;
    function queueRecord(record) {
        if (observers.size === 0) return;
        for (const observer of observers) {
            for (const [target, options] of observer._targets) {
                const inside = record.target === target || (options.subtree && target.contains(record.target));
                if (!inside) continue;
                if (record.type === "attributes") {
                    if (!options.attributes) continue;
                    if (options.attributeFilter && !options.attributeFilter.includes(record.attributeName)) continue;
                } else if (record.type === "childList" && !options.childList) continue;
                else if (record.type === "characterData" && !options.characterData) continue;
                const copy = Object.assign({}, record);
                if (!(options.attributeOldValue || options.characterDataOldValue)) copy.oldValue = null;
                if (observer._records.length < 4096) observer._records.push(copy);
                break;
            }
        }
        if (!mutationQueued) {
            mutationQueued = true;
            microtask(deliverMutations);
        }
    }
    function deliverMutations() {
        mutationQueued = false;
        for (const observer of Array.from(observers)) {
            const records = observer.takeRecords();
            if (records.length) guard(observer._callback, observer, [records, observer]);
        }
    }
    function record(type, target, extra = {}) {
        queueRecord(Object.assign({
            type, target, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null,
            attributeName: null, attributeNamespace: null, oldValue: null,
        }, extra));
    }
    class MutationObserver {
        constructor(callback) {
            if (typeof callback !== "function") throw new TypeError("Callback inválido.");
            this._callback = callback;
            this._targets = new Map();
            this._records = [];
        }
        observe(target, options = {}) {
            if (!(target instanceof Node)) throw new TypeError("Alvo inválido.");
            const normalized = Object.assign({}, options);
            if (normalized.attributeFilter || normalized.attributeOldValue) normalized.attributes ??= true;
            if (normalized.characterDataOldValue) normalized.characterData ??= true;
            this._targets.set(target, normalized);
            observers.add(this);
        }
        disconnect() { this._targets.clear(); this._records = []; observers.delete(this); }
        takeRecords() { const records = this._records; this._records = []; return records; }
    }

    // ------------------------------------------------------------ the nodes

    function handleOf(node) {
        if (node == null || node[HANDLE] === undefined) throw new TypeError("Esperado um Node.");
        return node[HANDLE];
    }

    const elementClasses = new Map();
    function wrap(handle) {
        if (handle == null || handle < 0) return null;
        let node = wrappers.get(handle);
        if (node) return node;
        const kind = native.kind(handle);
        if (kind === 9) node = Object.create(Document.prototype);
        else if (kind === 3) node = Object.create((comments.has(handle) ? Comment : Text).prototype);
        else if (kind === 1) {
            if (fragments.has(handle)) node = Object.create(DocumentFragment.prototype);
            else {
                const name = native.name(handle);
                node = Object.create((elementClasses.get(name) ?? HTMLElement).prototype);
            }
        } else return null;
        Object.defineProperty(node, HANDLE, { value: handle });
        wrappers.set(handle, node);
        return node;
    }

    class NodeList extends Array {
        item(index) { return this[index] ?? null; }
        static get [Symbol.species]() { return Array; }
    }
    function list(handles) {
        const result = new NodeList();
        for (const handle of handles) result.push(wrap(handle));
        return result;
    }

    function escapeName(value) { return String(value).replace(/[^\w-]/g, (ch) => "\\" + ch); }

    class Node extends EventTarget {
        get nodeType() { return 1; }
        get nodeName() { return ""; }
        get ownerDocument() { return this.nodeType === 9 ? null : document; }
        get parentNode() { return wrap(native.parent(this[HANDLE])); }
        get parentElement() {
            const parent = this.parentNode;
            return parent instanceof Element && !(parent instanceof DocumentFragment) ? parent : null;
        }
        get childNodes() { return list(native.children(this[HANDLE])); }
        get firstChild() { const kids = native.children(this[HANDLE]); return wrap(kids[0]); }
        get lastChild() { const kids = native.children(this[HANDLE]); return wrap(kids[kids.length - 1]); }
        get nextSibling() { return sibling(this, 1, false); }
        get previousSibling() { return sibling(this, -1, false); }
        get isConnected() { return native.connected(this[HANDLE]); }
        get baseURI() { return location.href; }
        hasChildNodes() { return native.children(this[HANDLE]).length > 0; }
        getRootNode() { let node = this; while (node.parentNode) node = node.parentNode; return node; }
        contains(other) {
            if (other == null) return false;
            let node = other;
            while (node) {
                if (node === this) return true;
                node = node.parentNode;
            }
            return false;
        }
        compareDocumentPosition(other) {
            if (other === this) return 0;
            if (this.contains(other)) return 20;
            if (other.contains(this)) return 10;
            if (!this.isConnected || !other.isConnected) return 1 | 32;
            const all = native.select(0, "*", false) ?? [];
            const order = (node) => node instanceof Element ? all.indexOf(node[HANDLE]) : all.indexOf(node.parentNode?.[HANDLE]);
            return order(other) > order(this) ? 4 : 2;
        }
        isSameNode(other) { return this === other; }
        isEqualNode(other) { return other instanceof Node && other.nodeType === this.nodeType && (this.outerHTML ?? this.textContent) === (other.outerHTML ?? other.textContent); }
        appendChild(node) { return insertNode(this, node, null); }
        insertBefore(node, before) { return insertNode(this, node, before ?? null); }
        removeChild(node) {
            if (!node || node.parentNode !== this) throw new DOMException("O nó não é filho deste elemento.", "NotFoundError");
            removeNode(node);
            return node;
        }
        replaceChild(node, old) {
            if (!old || old.parentNode !== this) throw new DOMException("O nó não é filho deste elemento.", "NotFoundError");
            if (node === old) return old;
            const next = old.nextSibling;
            removeNode(old);
            insertNode(this, node, next);
            return old;
        }
        cloneNode(deep = false) {
            const handle = native.clone(this[HANDLE], Boolean(deep));
            if (handle == null) throw new DOMException("Limite de nós atingido.", "QuotaExceededError");
            if (comments.has(this[HANDLE])) comments.set(handle, comments.get(this[HANDLE]));
            if (fragments.has(this[HANDLE])) fragments.add(handle);
            return wrap(handle);
        }
        normalize() {}
        get textContent() { return native.text(this[HANDLE]); }
        set textContent(value) {
            const removed = this.childNodes;
            native.setText(this[HANDLE], value == null ? "" : String(value));
            record("childList", this, { removedNodes: removed, addedNodes: this.childNodes });
        }
        get nodeValue() { return null; }
        set nodeValue(_) {}
    }
    Node.ELEMENT_NODE = 1; Node.TEXT_NODE = 3; Node.COMMENT_NODE = 8; Node.DOCUMENT_NODE = 9;
    Node.DOCUMENT_FRAGMENT_NODE = 11;
    Node.DOCUMENT_POSITION_DISCONNECTED = 1; Node.DOCUMENT_POSITION_PRECEDING = 2;
    Node.DOCUMENT_POSITION_FOLLOWING = 4; Node.DOCUMENT_POSITION_CONTAINS = 8;
    Node.DOCUMENT_POSITION_CONTAINED_BY = 16;

    function sibling(node, step, elementsOnly) {
        const parent = native.parent(node[HANDLE]);
        if (parent == null) return null;
        const kids = native.children(parent);
        let index = kids.indexOf(node[HANDLE]) + step;
        while (index >= 0 && index < kids.length) {
            if (!elementsOnly || native.kind(kids[index]) === 1) return wrap(kids[index]);
            index += step;
        }
        return null;
    }

    function toNode(value) {
        if (value instanceof Node) return value;
        return document.createTextNode(String(value));
    }

    function insertNode(parent, node, before) {
        if (!(node instanceof Node)) throw new TypeError("appendChild requer um Node.");
        if (before !== null && before !== undefined && !(before instanceof Node)) throw new TypeError("Referência inválida.");
        if (node instanceof DocumentFragment) {
            for (const child of node.childNodes) insertNode(parent, child, before);
            return node;
        }
        const handle = handleOf(node);
        const oldParent = node.parentNode;
        if (oldParent) record("childList", oldParent, { removedNodes: [node] });
        const previous = before ? before.previousSibling : parent.lastChild;
        if (!native.insert(handleOf(parent), handle, before ? handleOf(before) : null)) {
            throw new DOMException("Inserção inválida na árvore.", "HierarchyRequestError");
        }
        record("childList", parent, { addedNodes: [node], previousSibling: previous, nextSibling: before ?? null });
        if (native.connected(handle)) connected(node);
        return node;
    }

    function removeNode(node) {
        const parent = node.parentNode;
        if (!parent) return;
        const previous = node.previousSibling;
        const next = node.nextSibling;
        native.remove(handleOf(node));
        record("childList", parent, { removedNodes: [node], previousSibling: previous, nextSibling: next });
    }

    // Nodes that do something when they enter the document.
    function connected(node, parsed = false) {
        if (!(node instanceof Element)) return;
        const handles = [node[HANDLE], ...(native.select(node[HANDLE], "script, img, link, iframe", false) ?? [])];
        for (const handle of handles) {
            const element = wrap(handle);
            const name = element.localName;
            if (name === "script") {
                if (parsed) started.add(handle);
                else startScript(element);
            } else if (name === "img") loadImage(element);
            else if (name === "link") loadStylesheet(element);
            else if (name === "iframe" && !parsed) setTimeout(() => element.isConnected && element.dispatchEvent(new Event("load")), 0);
        }
    }

    // Children helpers shared by elements, documents and fragments.
    const ParentNode = {
        get children() { return list(native.children(this[HANDLE]).filter((handle) => native.kind(handle) === 1)); },
        get childElementCount() { return native.children(this[HANDLE]).filter((handle) => native.kind(handle) === 1).length; },
        get firstElementChild() { return wrap(native.children(this[HANDLE]).find((handle) => native.kind(handle) === 1)); },
        get lastElementChild() { return wrap(native.children(this[HANDLE]).findLast((handle) => native.kind(handle) === 1)); },
        querySelector(selector) { return wrap(query(this[HANDLE], selector, true)[0]); },
        querySelectorAll(selector) { return list(query(this[HANDLE], selector, false)); },
        getElementsByTagName(name) {
            name = String(name);
            return list(query(this[HANDLE], name === "*" ? "*" : escapeName(name.toLowerCase()), false));
        },
        getElementsByClassName(names) {
            const selector = String(names).trim().split(/\s+/).filter(Boolean).map((name) => "." + escapeName(name)).join("");
            return selector ? list(query(this[HANDLE], selector, false)) : list([]);
        },
        append(...nodes) { for (const node of nodes) insertNode(this, toNode(node), null); },
        prepend(...nodes) { const first = this.firstChild; for (const node of nodes) insertNode(this, toNode(node), first); },
        replaceChildren(...nodes) {
            for (const child of this.childNodes) removeNode(child);
            this.append(...nodes);
        },
    };
    function query(scope, selector, first) {
        const result = native.select(scope, String(selector), first);
        if (result == null) {
            const fallback = fallbackQuery(scope, String(selector), first);
            if (fallback) return fallback;
            throw new DOMException(`Seletor CSS não suportado: ${selector}`, "SyntaxError");
        }
        return result;
    }
    // A few pseudo-classes outside the native subset, applied as filters.
    function fallbackQuery(scope, selector, first) {
        const parts = splitSelectorList(selector);
        if (parts.length > 1) {
            const seen = new Set();
            for (const part of parts) {
                const found = query(scope, part, false);
                for (const handle of found) seen.add(handle);
            }
            const all = native.select(scope, "*", false) ?? [];
            const result = all.filter((handle) => seen.has(handle));
            return first ? result.slice(0, 1) : result;
        }
        const match = /^(.*?):(not|last-child|only-child|checked|disabled|enabled|visible|hidden|first-of-type|last-of-type|nth-child\(\s*(\d+)\s*\)|empty)(?:\((.*)\))?\s*$/.exec(selector);
        if (!match) return null;
        const base = match[1].trim() || "*";
        const candidates = native.select(scope, base, false);
        if (candidates == null) return null;
        const pseudo = match[2];
        const test = (handle) => {
            const element = wrap(handle);
            if (pseudo === "not") return !element.matches(match[4]);
            if (pseudo === "last-child") return element.nextElementSibling === null;
            if (pseudo === "only-child") return element.parentNode?.childElementCount === 1;
            if (pseudo === "checked") return element.hasAttribute("checked") || element.hasAttribute("selected");
            if (pseudo === "disabled") return element.hasAttribute("disabled");
            if (pseudo === "enabled") return !element.hasAttribute("disabled");
            if (pseudo === "empty") return element.childNodes.length === 0;
            if (pseudo === "visible") return element.getBoundingClientRect().width > 0;
            if (pseudo === "hidden") return element.getBoundingClientRect().width === 0;
            if (pseudo.startsWith("nth-child")) return element.parentNode && Array.from(element.parentNode.children).indexOf(element) + 1 === Number(match[3]);
            const same = (other) => other.localName === element.localName;
            if (pseudo === "first-of-type") return Array.from(element.parentNode?.children ?? []).find(same) === element;
            if (pseudo === "last-of-type") return Array.from(element.parentNode?.children ?? []).findLast(same) === element;
            return false;
        };
        const result = candidates.filter(test);
        return first ? result.slice(0, 1) : result;
    }
    function splitSelectorList(selector) {
        const parts = [];
        let depth = 0, start = 0, quote = null;
        for (let index = 0; index < selector.length; index++) {
            const ch = selector[index];
            if (quote) { if (ch === quote) quote = null; continue; }
            if (ch === '"' || ch === "'") quote = ch;
            else if (ch === "(" || ch === "[") depth++;
            else if (ch === ")" || ch === "]") depth--;
            else if (ch === "," && depth === 0) { parts.push(selector.slice(start, index).trim()); start = index + 1; }
        }
        parts.push(selector.slice(start).trim());
        return parts.filter(Boolean);
    }
    const ChildNode = {
        remove() { removeNode(this); },
        before(...nodes) { const parent = this.parentNode; if (parent) for (const node of nodes) insertNode(parent, toNode(node), this); },
        after(...nodes) {
            const parent = this.parentNode;
            if (!parent) return;
            const next = this.nextSibling;
            for (const node of nodes) insertNode(parent, toNode(node), next);
        },
        replaceWith(...nodes) { const parent = this.parentNode; if (parent) { this.before(...nodes); removeNode(this); } },
        get nextElementSibling() { return sibling(this, 1, true); },
        get previousElementSibling() { return sibling(this, -1, true); },
    };
    function mixin(target, source) {
        for (const key of Object.getOwnPropertyNames(source)) {
            Object.defineProperty(target.prototype, key, Object.getOwnPropertyDescriptor(source, key));
        }
    }

    class CharacterData extends Node {
        get data() { return comments.has(this[HANDLE]) ? comments.get(this[HANDLE]) : native.data(this[HANDLE]) ?? ""; }
        set data(value) {
            const old = this.data;
            if (comments.has(this[HANDLE])) comments.set(this[HANDLE], String(value));
            else native.setData(this[HANDLE], String(value ?? ""));
            record("characterData", this, { oldValue: old });
        }
        get length() { return this.data.length; }
        get nodeValue() { return this.data; }
        set nodeValue(value) { this.data = value; }
        get textContent() { return this.data; }
        set textContent(value) { this.data = value; }
        appendData(value) { this.data += String(value); }
        substringData(offset, count) { return this.data.substr(offset, count); }
    }
    mixin(CharacterData, ChildNode);
    class Text extends CharacterData {
        constructor(value = "") {
            super();
            const handle = native.createText(String(value));
            if (handle == null) throw new DOMException("Limite de nós atingido.", "QuotaExceededError");
            Object.defineProperty(this, HANDLE, { value: handle });
            wrappers.set(handle, this);
        }
        get nodeType() { return 3; }
        get nodeName() { return "#text"; }
        get wholeText() { return this.data; }
        splitText(offset) {
            const rest = document.createTextNode(this.data.slice(offset));
            this.data = this.data.slice(0, offset);
            this.after(rest);
            return rest;
        }
    }
    class Comment extends CharacterData {
        get nodeType() { return 8; }
        get nodeName() { return "#comment"; }
        get textContent() { return this.data; }
    }

    // ---------------------------------------------------------- attributes

    function setAttr(element, name, value) {
        const handle = element[HANDLE];
        name = String(name).toLowerCase();
        value = String(value);
        const old = native.attr(handle, name);
        if (old === value) return;
        if (!native.setAttr(handle, name, value)) {
            throw new DOMException(`Atributo inválido: ${name}`, "InvalidCharacterError");
        }
        record("attributes", element, { attributeName: name, oldValue: old });
        attributeChanged(element, name);
    }
    function removeAttr(element, name) {
        const handle = element[HANDLE];
        name = String(name).toLowerCase();
        const old = native.attr(handle, name);
        if (old == null) return;
        native.removeAttr(handle, name);
        record("attributes", element, { attributeName: name, oldValue: old });
        attributeChanged(element, name);
    }
    function attributeChanged(element, name) {
        const tag = element.localName;
        if (!element.isConnected) return;
        if (tag === "img" && (name === "src" || name === "srcset" || name === "data-src")) loadImage(element);
        else if (tag === "link" && (name === "href" || name === "rel")) loadStylesheet(element);
        else if (tag === "script" && name === "src") startScript(element);
    }

    class DOMTokenList {
        constructor(element, attribute) { this._element = element; this._attribute = attribute; }
        _tokens() { return (this._element.getAttribute(this._attribute) ?? "").split(/\s+/).filter(Boolean); }
        _set(tokens) { setAttr(this._element, this._attribute, Array.from(new Set(tokens)).join(" ")); }
        get length() { return this._tokens().length; }
        get value() { return this._element.getAttribute(this._attribute) ?? ""; }
        set value(value) { setAttr(this._element, this._attribute, value); }
        item(index) { return this._tokens()[index] ?? null; }
        contains(token) { return this._tokens().includes(String(token)); }
        // Every token is accepted: frames never load, so none can fail.
        supports() { return true; }
        add(...tokens) {
            const current = this._tokens();
            const next = current.concat(tokens.map(String).filter((token) => !current.includes(token)));
            if (next.length !== current.length || !this._element.hasAttribute(this._attribute)) this._set(next);
        }
        remove(...tokens) {
            const current = this._tokens();
            const removed = new Set(tokens.map(String));
            const next = current.filter((token) => !removed.has(token));
            if (next.length !== current.length) this._set(next);
        }
        toggle(token, force) {
            token = String(token);
            const has = this.contains(token);
            const want = force === undefined ? !has : Boolean(force);
            if (want && !has) this.add(token);
            if (!want && has) this.remove(token);
            return want;
        }
        replace(old, token) {
            if (!this.contains(old)) return false;
            this._set(this._tokens().map((item) => item === old ? String(token) : item));
            return true;
        }
        supports() { return true; }
        forEach(callback, self) { this._tokens().forEach(callback, self); }
        entries() { return this._tokens().entries(); }
        keys() { return this._tokens().keys(); }
        values() { return this._tokens().values(); }
        toString() { return this.value; }
        [Symbol.iterator]() { return this._tokens()[Symbol.iterator](); }
    }

    function camelToKebab(name) {
        if (name === "cssFloat") return "float";
        return name.replace(/[A-Z]/g, (ch) => "-" + ch.toLowerCase()).replace(/^(webkit|moz|ms)-/, "-$1-");
    }
    function parseDeclarations(text) {
        const map = new Map();
        for (const part of String(text ?? "").split(";")) {
            const index = part.indexOf(":");
            if (index < 0) continue;
            const name = part.slice(0, index).trim().toLowerCase();
            const value = part.slice(index + 1).trim();
            if (name) map.set(name, value);
        }
        return map;
    }
    function styleDeclaration(element) {
        const read = () => parseDeclarations(element.getAttribute("style"));
        const write = (map) => {
            const text = Array.from(map, ([name, value]) => `${name}: ${value}`).join("; ");
            if (text) setAttr(element, "style", text);
            else removeAttr(element, "style");
        };
        const api = {
            getPropertyValue(name) { return read().get(String(name).toLowerCase()) ?? ""; },
            setProperty(name, value, priority) {
                const map = read();
                name = String(name).toLowerCase();
                if (value === null || value === undefined || value === "") map.delete(name);
                else map.set(name, String(value) + (priority === "important" ? " !important" : ""));
                write(map);
            },
            removeProperty(name) {
                const map = read();
                const old = map.get(String(name).toLowerCase()) ?? "";
                map.delete(String(name).toLowerCase());
                write(map);
                return old;
            },
            getPropertyPriority() { return ""; },
            item(index) { return Array.from(read().keys())[index] ?? ""; },
        };
        return new Proxy(api, {
            get(target, key) {
                if (typeof key === "symbol") return undefined;
                if (key in target) return target[key];
                if (key === "cssText") return element.getAttribute("style") ?? "";
                if (key === "length") return read().size;
                if (/^\d+$/.test(key)) return target.item(Number(key));
                return read().get(camelToKebab(key)) ?? "";
            },
            set(target, key, value) {
                if (typeof key === "symbol") return true;
                if (key === "cssText") {
                    if (value) setAttr(element, "style", String(value));
                    else removeAttr(element, "style");
                } else target.setProperty(key.startsWith("--") ? key : camelToKebab(key), value);
                return true;
            },
            has(target, key) { return key in target || typeof key === "string"; },
        });
    }
    function dataset(element) {
        const toAttribute = (key) => "data-" + String(key).replace(/[A-Z]/g, (ch) => "-" + ch.toLowerCase());
        return new Proxy({}, {
            get(_, key) { return typeof key === "string" ? element.getAttribute(toAttribute(key)) ?? undefined : undefined; },
            set(_, key, value) { if (typeof key === "string") setAttr(element, toAttribute(key), value); return true; },
            deleteProperty(_, key) { if (typeof key === "string") removeAttr(element, toAttribute(key)); return true; },
            has(_, key) { return typeof key === "string" && element.hasAttribute(toAttribute(key)); },
            ownKeys() {
                return element.getAttributeNames().filter((name) => name.startsWith("data-"))
                    .map((name) => name.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase()));
            },
            getOwnPropertyDescriptor(_, key) {
                const value = typeof key === "string" ? element.getAttribute(toAttribute(key)) : null;
                return value == null ? undefined : { value, writable: true, enumerable: true, configurable: true };
            },
        });
    }

    const styles = new WeakMap();
    const classLists = new WeakMap();
    const datasets = new WeakMap();
    const values = new WeakMap();

    class NamedNodeMap extends Array {
        item(index) { return this[index] ?? null; }
        getNamedItem(name) { return this.find((attribute) => attribute.name === String(name).toLowerCase()) ?? null; }
        getNamedItemNS(_, name) { return this.getNamedItem(name); }
    }

    class Element extends Node {
        get nodeType() { return 1; }
        get localName() { return native.name(this[HANDLE]); }
        get tagName() { return this.localName.toUpperCase(); }
        get nodeName() { return this.tagName; }
        get namespaceURI() { return this.localName === "svg" ? "http://www.w3.org/2000/svg" : "http://www.w3.org/1999/xhtml"; }
        get prefix() { return null; }
        get id() { return this.getAttribute("id") ?? ""; }
        set id(value) { setAttr(this, "id", value); }
        get className() { return this.getAttribute("class") ?? ""; }
        set className(value) { setAttr(this, "class", value); }
        get classList() {
            let tokens = classLists.get(this);
            if (!tokens) { tokens = new DOMTokenList(this, "class"); classLists.set(this, tokens); }
            return tokens;
        }
        set classList(value) { setAttr(this, "class", value); }
        get slot() { return this.getAttribute("slot") ?? ""; }
        get attributes() {
            const flat = native.attrs(this[HANDLE]);
            const result = new NamedNodeMap();
            for (let index = 0; index < flat.length; index += 2) {
                result.push({ name: flat[index], localName: flat[index], value: flat[index + 1], nodeName: flat[index], nodeValue: flat[index + 1], specified: true, ownerElement: this });
            }
            return result;
        }
        getAttribute(name) { return native.attr(this[HANDLE], String(name).toLowerCase()) ?? null; }
        getAttributeNS(_, name) { return this.getAttribute(name); }
        getAttributeNames() { return native.attrs(this[HANDLE]).filter((_, index) => index % 2 === 0); }
        hasAttribute(name) { return this.getAttribute(name) != null; }
        hasAttributeNS(_, name) { return this.hasAttribute(name); }
        hasAttributes() { return native.attrs(this[HANDLE]).length > 0; }
        setAttribute(name, value) { setAttr(this, name, value); }
        setAttributeNS(_, name, value) { setAttr(this, String(name).replace(/^.*:/, ""), value); }
        removeAttribute(name) { removeAttr(this, name); }
        removeAttributeNS(_, name) { removeAttr(this, name); }
        toggleAttribute(name, force) {
            const has = this.hasAttribute(name);
            const want = force === undefined ? !has : Boolean(force);
            if (want && !has) setAttr(this, name, "");
            if (!want && has) removeAttr(this, name);
            return want;
        }
        getAttributeNode(name) { return this.attributes.getNamedItem(name); }
        matches(selector) {
            const result = native.matches(this[HANDLE], String(selector));
            if (result == null) {
                const parent = this.parentNode ?? this;
                return query(parent[HANDLE] ?? 0, selector, false).includes(this[HANDLE]) ||
                    query(0, selector, false).includes(this[HANDLE]);
            }
            return result;
        }
        webkitMatchesSelector(selector) { return this.matches(selector); }
        msMatchesSelector(selector) { return this.matches(selector); }
        closest(selector) {
            let node = this;
            while (node instanceof Element) {
                if (node.matches(selector)) return node;
                node = node.parentNode;
            }
            return null;
        }
        get innerHTML() { return native.html(this[HANDLE]); }
        set innerHTML(value) {
            const removed = this.childNodes;
            if (!native.setHtml(this[HANDLE], value == null ? "" : String(value))) {
                throw new DOMException("HTML inválido ou acima do limite.", "SyntaxError");
            }
            record("childList", this, { removedNodes: removed, addedNodes: this.childNodes });
            if (this.isConnected) connected(this, true);
            else for (const handle of native.select(this[HANDLE], "script", false) ?? []) started.add(handle);
        }
        get outerHTML() { return native.outer(this[HANDLE]); }
        set outerHTML(value) {
            const parent = this.parentNode;
            if (!parent) return;
            const nodes = fragmentNodes(String(value));
            for (const node of nodes) insertNode(parent, node, this);
            removeNode(this);
        }
        get innerText() { return this.textContent; }
        set innerText(value) { this.textContent = value; }
        get outerText() { return this.textContent; }
        insertAdjacentHTML(position, html) {
            const nodes = fragmentNodes(String(html));
            for (const node of nodes) started.add(node[HANDLE]);
            adjacent(this, position, nodes);
        }
        insertAdjacentElement(position, element) { adjacent(this, position, [element]); return element; }
        insertAdjacentText(position, text) { adjacent(this, position, [document.createTextNode(text)]); }
        getBoundingClientRect() {
            const rect = native.rect(this[HANDLE]);
            const [x, y, width, height] = rect ?? [0, 0, 0, 0];
            return new DOMRect(x, rect ? y - scrollY : 0, width, height);
        }
        getClientRects() {
            const rect = this.getBoundingClientRect();
            return rect.width || rect.height ? [rect] : [];
        }
        get offsetWidth() { return native.rect(this[HANDLE])?.[2] ?? 0; }
        get offsetHeight() { return native.rect(this[HANDLE])?.[3] ?? 0; }
        get offsetLeft() { return native.rect(this[HANDLE])?.[0] ?? 0; }
        get offsetTop() { return native.rect(this[HANDLE])?.[1] ?? 0; }
        get offsetParent() { return this.isConnected ? document.body : null; }
        get clientWidth() { return this === document.documentElement ? viewportWidth : this.offsetWidth; }
        get clientHeight() { return this === document.documentElement ? viewportHeight : this.offsetHeight; }
        get clientTop() { return 0; }
        get clientLeft() { return 0; }
        get scrollWidth() { return this.offsetWidth; }
        get scrollHeight() { return this === document.documentElement || this === document.body ? native.pageHeight() : this.offsetHeight; }
        get scrollTop() { return this === document.documentElement || this === document.body ? scrollY : 0; }
        set scrollTop(value) { if (this === document.documentElement || this === document.body) window.scrollTo(0, value); }
        get scrollLeft() { return 0; }
        set scrollLeft(_) {}
        scrollIntoView() {
            const rect = native.rect(this[HANDLE]);
            if (rect) native.effect("scroll", String(Math.max(0, rect[1])));
        }
        scroll() {}
        scrollTo() {}
        scrollBy() {}
        focus() {
            if (!this.isConnected) return;
            // A text field the page focuses, as decorated fields do on click,
            // becomes the one the user types into, even if already focused.
            const editable = this.localName === "textarea"
                || (this.localName === "input" && ["", "text", "search", "email", "tel", "url", "number", "password"].includes(this.type));
            if (editable && !this.disabled) native.effect("focus", String(this[HANDLE]));
            if (activeElement === this) return;
            const previous = activeElement && activeElement.isConnected ? activeElement : null;
            activeElement = this;
            if (previous) {
                fire(previous, "blur", { bubbles: false, relatedTarget: this }, FocusEvent);
                fire(previous, "focusout", { bubbles: true, relatedTarget: this }, FocusEvent);
            }
            fire(this, "focus", { bubbles: false, relatedTarget: previous }, FocusEvent);
            fire(this, "focusin", { bubbles: true, relatedTarget: previous }, FocusEvent);
        }
        blur() {
            if (activeElement !== this) return;
            activeElement = null;
            fire(this, "blur", { bubbles: false, relatedTarget: null }, FocusEvent);
            fire(this, "focusout", { bubbles: true, relatedTarget: null }, FocusEvent);
        }
        click() {
            const event = new MouseEvent("click", { bubbles: true, cancelable: true, view: window });
            const proceed = this.dispatchEvent(event);
            if (proceed) {
                const href = activateElement(this);
                if (href) native.effect("navigate", href);
            }
            return event;
        }
        animate() { return { finished: Promise.resolve(), cancel() {}, play() {}, pause() {}, addEventListener() {}, onfinish: null }; }
        getAnimations() { return []; }
        attachShadow() { throw new DOMException("Shadow DOM indisponível.", "NotSupportedError"); }
        requestFullscreen() { return Promise.reject(new DOMException("Indisponível.", "NotAllowedError")); }
    }
    mixin(Element, ParentNode);
    mixin(Element, ChildNode);

    function adjacent(element, position, nodes) {
        switch (String(position).toLowerCase()) {
            case "beforebegin": if (element.parentNode) for (const node of nodes) insertNode(element.parentNode, node, element); break;
            case "afterbegin": { const first = element.firstChild; for (const node of nodes) insertNode(element, node, first); break; }
            case "beforeend": for (const node of nodes) insertNode(element, node, null); break;
            case "afterend": { const next = element.nextSibling; if (element.parentNode) for (const node of nodes) insertNode(element.parentNode, node, next); break; }
            default: throw new DOMException("Posição inválida.", "SyntaxError");
        }
    }

    function fragmentNodes(html) {
        const handles = native.fragment(html);
        if (handles == null) throw new DOMException("HTML inválido ou acima do limite.", "SyntaxError");
        return handles.map(wrap);
    }

    function reflect(prototype, property, attribute = property.toLowerCase(), kind = "string") {
        Object.defineProperty(prototype, property, {
            configurable: true,
            get() {
                const value = this.getAttribute(attribute);
                if (kind === "boolean") return value != null;
                if (kind === "number") { const number = parseInt(value ?? "", 10); return Number.isNaN(number) ? 0 : number; }
                if (kind === "url") return value == null || value === "" ? "" : resolveURL(value);
                return value ?? "";
            },
            set(value) {
                if (kind === "boolean") { if (value) setAttr(this, attribute, ""); else removeAttr(this, attribute); }
                else setAttr(this, attribute, value);
            },
        });
    }

    class HTMLElement extends Element {
        get style() {
            let style = styles.get(this);
            if (!style) { style = styleDeclaration(this); styles.set(this, style); }
            return style;
        }
        set style(value) { setAttr(this, "style", value); }
        get dataset() {
            let data = datasets.get(this);
            if (!data) { data = dataset(this); datasets.set(this, data); }
            return data;
        }
        get isContentEditable() { return false; }
        get offsetParent() { return this.isConnected ? document.body : null; }
    }
    for (const [property, attribute, kind] of [["title", "title"], ["lang", "lang"], ["dir", "dir"],
        ["hidden", "hidden", "boolean"], ["tabIndex", "tabindex", "number"], ["accessKey", "accesskey"],
        ["draggable", "draggable", "boolean"], ["translate", "translate"], ["contentEditable", "contenteditable"],
        ["inert", "inert", "boolean"], ["nonce", "nonce"]]) {
        reflect(HTMLElement.prototype, property, attribute, kind);
    }

    // Merges property descriptors, so getters are copied rather than read.
    function merge(...sources) {
        const target = {};
        for (const source of sources) Object.defineProperties(target, Object.getOwnPropertyDescriptors(source));
        return target;
    }
    function elementClass(name, tags, properties = [], extra = {}) {
        const Class = { [name]: class extends HTMLElement {} }[name];
        for (const [property, attribute, kind] of properties) reflect(Class.prototype, property, attribute ?? property.toLowerCase(), kind);
        for (const key of Object.getOwnPropertyNames(extra)) Object.defineProperty(Class.prototype, key, Object.getOwnPropertyDescriptor(extra, key));
        for (const tag of tags) elementClasses.set(tag, Class);
        global[name] = Class;
        return Class;
    }
    const urlParts = {
        get protocol() { return new URL(this.href || "about:blank").protocol; },
        get host() { return this.href ? new URL(this.href).host : ""; },
        get hostname() { return this.href ? new URL(this.href).hostname : ""; },
        get port() { return this.href ? new URL(this.href).port : ""; },
        get pathname() { return this.href ? new URL(this.href).pathname : ""; },
        get search() { return this.href ? new URL(this.href).search : ""; },
        get hash() { return this.href ? new URL(this.href).hash : ""; },
        get origin() { return this.href ? new URL(this.href).origin : ""; },
        toString() { return this.href; },
    };
    elementClass("HTMLAnchorElement", ["a"], [["href", "href", "url"], ["target"], ["rel"], ["download"], ["hreflang"], ["type"], ["referrerPolicy", "referrerpolicy"]], merge({
        get text() { return this.textContent; },
        get relList() { return new DOMTokenList(this, "rel"); },
    }, urlParts));
    elementClass("HTMLAreaElement", ["area"], [["href", "href", "url"], ["target"], ["alt"], ["rel"]], urlParts);
    const imageExtra = {
        get complete() { return imageState.get(this[HANDLE]) !== "loading"; },
        get naturalWidth() { return imageState.get(this[HANDLE]) === "loaded" ? this.offsetWidth || 1 : 0; },
        get naturalHeight() { return imageState.get(this[HANDLE]) === "loaded" ? this.offsetHeight || 1 : 0; },
        get currentSrc() { return this.src; },
        get x() { return this.offsetLeft; },
        get y() { return this.offsetTop; },
        decode() { return Promise.resolve(); },
    };
    elementClass("HTMLImageElement", ["img"], [["src", "src", "url"], ["srcset"], ["sizes"], ["alt"], ["crossOrigin", "crossorigin"], ["useMap", "usemap"], ["isMap", "ismap", "boolean"], ["width", "width", "number"], ["height", "height", "number"], ["loading"], ["decoding"], ["referrerPolicy", "referrerpolicy"], ["fetchPriority", "fetchpriority"]], imageExtra);
    elementClass("HTMLScriptElement", ["script"], [["src", "src", "url"], ["type"], ["async", "async", "boolean"], ["defer", "defer", "boolean"], ["crossOrigin", "crossorigin"], ["integrity"], ["noModule", "nomodule", "boolean"], ["charset"], ["referrerPolicy", "referrerpolicy"]], {
        get text() { return this.textContent; },
        set text(value) { this.textContent = value; },
    });
    elementClass("HTMLLinkElement", ["link"], [["href", "href", "url"], ["rel"], ["media"], ["type"], ["as"], ["crossOrigin", "crossorigin"], ["integrity"], ["hreflang"], ["sizes"]], {
        get relList() { return new DOMTokenList(this, "rel"); },
        get sheet() { return /(^|\s)stylesheet(\s|$)/i.test(this.rel) ? sheetOf(this) : null; },
    });
    elementClass("HTMLStyleElement", ["style"], [["media"], ["type"]], { get sheet() { return sheetOf(this); } });
    elementClass("HTMLMetaElement", ["meta"], [["name"], ["content"], ["httpEquiv", "http-equiv"], ["charset"]]);
    // Frames never load: each behaves like a cross-origin frame whose page
    // stays out of reach. Its window takes messages and drops them, and its
    // document is null, so login and ad libraries carry on without it.
    const frameWindows = new WeakMap();
    function frameWindow(element) {
        let proxy = frameWindows.get(element);
        if (!proxy) {
            proxy = Object.freeze({
                postMessage() {},
                addEventListener() {},
                removeEventListener() {},
                focus() {},
                blur() {},
                close() {},
                get closed() { return !element.isConnected; },
                get parent() { return window; },
                get top() { return window; },
                get opener() { return null; },
                get frames() { return proxy; },
                get self() { return proxy; },
                get window() { return proxy; },
                length: 0,
                location: Object.freeze({ href: "about:blank", replace() {}, assign() {} }),
            });
            frameWindows.set(element, proxy);
        }
        return proxy;
    }
    elementClass("HTMLIFrameElement", ["iframe"], [["src", "src", "url"], ["name"], ["width"], ["height"], ["allow"], ["loading"], ["srcdoc"]], {
        get sandbox() { return new DOMTokenList(this, "sandbox"); },
        set sandbox(value) { setAttr(this, "sandbox", value); },
        get contentWindow() { return this.isConnected ? frameWindow(this) : null; },
        get contentDocument() { return null; },
    });
    const formValue = {
        get value() {
            if (values.has(this)) return values.get(this);
            if (this.localName === "textarea") return this.textContent;
            if (this.localName === "select") {
                const option = this.querySelector("option[selected]") ?? this.querySelector("option");
                return option ? option.value : "";
            }
            return this.getAttribute("value") ?? (this.type === "checkbox" || this.type === "radio" ? "on" : "");
        },
        set value(value) {
            const text = String(value ?? "");
            values.set(this, text);
            if (this.localName === "input" || this.localName === "textarea") {
                native.setValue(this[HANDLE], text);
            }
        },
        get defaultValue() { return this.getAttribute("value") ?? ""; },
        set defaultValue(value) { setAttr(this, "value", value); },
        get form() {
            const id = this.getAttribute("form");
            if (id) {
                const owner = document.getElementById(id);
                return owner && owner.localName === "form" ? owner : null;
            }
            return this.closest("form");
        },
        get labels() { return []; },
        get validity() { return { valid: true, valueMissing: false, typeMismatch: false, patternMismatch: false, tooLong: false, tooShort: false, rangeUnderflow: false, rangeOverflow: false, stepMismatch: false, badInput: false, customError: false }; },
        get validationMessage() { return ""; },
        get willValidate() { return true; },
        checkValidity() { return true; },
        reportValidity() { return true; },
        setCustomValidity() {},
        select() {},
        setSelectionRange() {},
        get selectionStart() { return this.value.length; },
        set selectionStart(_) {},
        get selectionEnd() { return this.value.length; },
        set selectionEnd(_) {},
        get selectionDirection() { return "none"; },
        set selectionDirection(_) {},
    };
    elementClass("HTMLInputElement", ["input"], [["type"], ["name"], ["placeholder"], ["checked", "checked", "boolean"], ["disabled", "disabled", "boolean"], ["readOnly", "readonly", "boolean"], ["required", "required", "boolean"], ["autocomplete"], ["min"], ["max"], ["step"], ["pattern"], ["maxLength", "maxlength", "number"], ["multiple", "multiple", "boolean"], ["accept"], ["src", "src", "url"], ["alt"], ["autofocus", "autofocus", "boolean"], ["size", "size", "number"], ["inputMode", "inputmode"]], merge({
        get type() { return (this.getAttribute("type") ?? "text").toLowerCase(); },
        set type(value) { setAttr(this, "type", value); },
        get defaultChecked() { return this.hasAttribute("checked"); },
        set defaultChecked(value) { if (value) setAttr(this, "checked", ""); else this.removeAttribute("checked"); },
        get files() { return []; },
        set files(_) {},
        get valueAsNumber() { const number = parseFloat(this.value); return Number.isFinite(number) ? number : NaN; },
        set valueAsNumber(value) { this.value = String(value); },
    }, formValue));
    elementClass("HTMLTextAreaElement", ["textarea"], [["name"], ["placeholder"], ["disabled", "disabled", "boolean"], ["readOnly", "readonly", "boolean"], ["required", "required", "boolean"], ["rows", "rows", "number"], ["cols", "cols", "number"], ["maxLength", "maxlength", "number"]], formValue);
    elementClass("HTMLSelectElement", ["select"], [["name"], ["disabled", "disabled", "boolean"], ["multiple", "multiple", "boolean"], ["required", "required", "boolean"]], merge({
        get options() { return this.querySelectorAll("option"); },
        get selectedIndex() { const options = Array.from(this.options); return Math.max(0, options.findIndex((option) => option.selected)); },
        set selectedIndex(index) { const option = this.options[index]; if (option) this.value = option.value; },
        get selectedOptions() { return Array.from(this.options).filter((option) => option.selected); },
        get type() { return this.multiple ? "select-multiple" : "select-one"; },
        get length() { return this.options.length; },
        add(option) { this.appendChild(option); },
    }, formValue));
    elementClass("HTMLOptionElement", ["option"], [["disabled", "disabled", "boolean"], ["label"], ["defaultSelected", "selected", "boolean"]], {
        get value() { return this.getAttribute("value") ?? this.textContent; },
        set value(value) { setAttr(this, "value", value); },
        get text() { return this.textContent; },
        set text(value) { this.textContent = value; },
        get selected() { return this.hasAttribute("selected"); },
        set selected(value) { if (value) setAttr(this, "selected", ""); else removeAttr(this, "selected"); },
        get index() { return this.parentNode ? Array.from(this.parentNode.children).indexOf(this) : 0; },
        get form() { return this.closest("form"); },
    });
    elementClass("HTMLButtonElement", ["button"], [["name"], ["disabled", "disabled", "boolean"], ["autofocus", "autofocus", "boolean"]], merge({
        get type() { return (this.getAttribute("type") ?? "submit").toLowerCase(); },
        set type(value) { setAttr(this, "type", value); },
    }, formValue));
    function formControls(form) {
        const list = [];
        const seen = new Set();
        const add = (el) => {
            if (!seen.has(el) && el.form === form) {
                seen.add(el);
                list.push(el);
            }
        };
        for (const el of form.querySelectorAll("input, select, textarea, button")) add(el);
        const id = form.getAttribute("id");
        if (id && form.isConnected) {
            for (const el of document.querySelectorAll("input[form], select[form], textarea[form], button[form]")) {
                if (el.getAttribute("form") === id) add(el);
            }
        }
        return list;
    }
    function isSubmitButton(element) {
        if (!element) return false;
        if (element.localName === "button") return element.type === "submit";
        if (element.localName === "input") return element.type === "submit" || element.type === "image";
        return false;
    }
    function defaultSubmitter(form) {
        return formControls(form).find((el) => !el.disabled && isSubmitButton(el)) ?? null;
    }
    function collectForm(form, submitter = null) {
        const entries = [];
        for (const el of formControls(form)) {
            if (el.disabled) continue;
            if (el.closest("fieldset[disabled]")) continue;
            const name = el.getAttribute("name");
            if (!name) continue;
            if (el.localName === "button") {
                if (el === submitter && el.type === "submit") entries.push([name, el.value]);
                continue;
            }
            if (el.localName === "input") {
                const type = el.type;
                if (type === "submit" || type === "image") {
                    if (el === submitter) entries.push([name, el.value]);
                    continue;
                }
                if (type === "button" || type === "reset" || type === "file") continue;
                if (type === "checkbox" || type === "radio") {
                    if (el.checked) entries.push([name, el.value]);
                    continue;
                }
                entries.push([name, el.value]);
                continue;
            }
            if (el.localName === "select") {
                const selected = el.selectedOptions;
                if (selected.length > 0) {
                    for (const option of selected) {
                        if (!option.disabled) entries.push([name, option.value]);
                    }
                } else {
                    const value = el.value;
                    if (value !== "") entries.push([name, value]);
                }
                continue;
            }
            if (el.localName === "textarea") {
                entries.push([name, el.value]);
            }
        }
        return entries;
    }
    function performSubmit(form, submitter = null) {
        if (!form.isConnected) return;
        const rawAction = submitter?.getAttribute("formaction") || form.getAttribute("action") || "";
        const action = resolveURL(rawAction || currentURL.href);
        const rawMethod = (submitter?.getAttribute("formmethod") || form.getAttribute("method") || "get").trim().toLowerCase();
        const method = rawMethod === "post" ? "POST" : "GET";
        const params = new URLSearchParams(collectForm(form, submitter)).toString();
        if (method === "POST") {
            native.effect("submit", JSON.stringify({
                url: action,
                body: params,
                content_type: "application/x-www-form-urlencoded",
            }));
        } else {
            let target = action;
            try {
                const url = new URL(action);
                url.search = params;
                target = url.href;
            } catch (_) {}
            native.effect("navigate", target);
        }
    }
    function activateElement(target) {
        if (!target || !target.isConnected) return "";
        const anchor = target.closest("a[href], area[href]");
        if (anchor) {
            const href = anchor.getAttribute("href").trim();
            if (href.startsWith("#")) { location.hash = href; return ""; }
            if (/^javascript:/i.test(href)) {
                runScript(anchor, decodeURIComponent(href.slice(11)));
                return "";
            }
            return resolveURL(href);
        }
        const control = target.closest("button, input");
        if (control && !control.disabled) {
            if (control.localName === "input" && control.type === "checkbox") {
                const desc = Object.getOwnPropertyDescriptor(global.HTMLInputElement.prototype, "checked");
                if (desc && desc.set) desc.set.call(control, !control.checked);
                else control.checked = !control.checked;
                fire(control, "input", { bubbles: true, composed: true }, InputEvent);
                fire(control, "change", { bubbles: true }, Event);
                return "";
            }
            if (control.localName === "input" && control.type === "radio") {
                if (!control.checked) {
                    const name = control.getAttribute("name");
                    if (name) {
                        const scope = control.form ?? document;
                        for (const other of scope.querySelectorAll("input[type=radio]")) {
                            if (other !== control && other.getAttribute("name") === name && other.form === control.form) {
                                other.checked = false;
                            }
                        }
                    }
                    const desc = Object.getOwnPropertyDescriptor(global.HTMLInputElement.prototype, "checked");
                    if (desc && desc.set) desc.set.call(control, true);
                    else control.checked = true;
                    fire(control, "input", { bubbles: true, composed: true }, InputEvent);
                    fire(control, "change", { bubbles: true }, Event);
                }
                return "";
            }
            if (isSubmitButton(control)) {
                const form = control.form;
                if (form) form.requestSubmit(control);
                return "";
            }
            if ((control.localName === "button" || control.localName === "input") && control.type === "reset") {
                const form = control.form;
                if (form) form.reset();
                return "";
            }
            return "";
        }
        const label = target.closest("label");
        if (label && !target.closest("select, textarea")) {
            const associated = label.control;
            if (associated && !associated.disabled) {
                associated.focus();
                if (associated.localName === "input" && (associated.type === "checkbox" || associated.type === "radio")) {
                    activateElement(associated);
                }
            }
        }
        return "";
    }
    elementClass("HTMLFormElement", ["form"], [["action", "action", "url"], ["method"], ["name"], ["target"], ["enctype"], ["noValidate", "novalidate", "boolean"], ["autocomplete"], ["acceptCharset", "accept-charset"]], {
        get elements() { return new NodeList(formControls(this)); },
        get length() { return formControls(this).length; },
        submit() { performSubmit(this, null); },
        requestSubmit(submitter = null) {
            if (submitter != null) {
                if (!isSubmitButton(submitter)) throw new TypeError("O elemento não é um botão de envio.");
                if (submitter.form !== this) throw new DOMException("O botão não pertence a este formulário.", "NotFoundError");
            }
            const event = new SubmitEvent("submit", { bubbles: true, cancelable: true, submitter: submitter ?? null });
            if (this.dispatchEvent(event)) performSubmit(this, submitter ?? null);
        },
        reset() {
            const event = new Event("reset", { bubbles: true, cancelable: true });
            if (!this.dispatchEvent(event)) return;
            for (const el of formControls(this)) {
                values.delete(el);
                if (el.localName === "input" || el.localName === "textarea") {
                    native.clearValue(el[HANDLE]);
                }
            }
        },
        checkValidity() { return true; },
        reportValidity() { return true; },
    });
    elementClass("HTMLLabelElement", ["label"], [["htmlFor", "for"]], { get control() { const id = this.htmlFor; return id ? document.getElementById(id) : this.querySelector("input, select, textarea"); } });
    elementClass("HTMLTemplateElement", ["template"], [], {
        get content() {
            const fragment = document.createDocumentFragment();
            for (const child of this.childNodes) fragment.appendChild(child.cloneNode(true));
            return fragment;
        },
    });
    const media = {
        play() { return Promise.reject(new DOMException("Mídia indisponível.", "NotSupportedError")); },
        pause() {},
        load() {},
        canPlayType() { return ""; },
        get paused() { return true; },
        get duration() { return NaN; },
        get readyState() { return 0; },
        get muted() { return true; },
        set muted(_) {},
        get volume() { return 0; },
        set volume(_) {},
        get currentTime() { return 0; },
        set currentTime(_) {},
    };
    global.HTMLMediaElement = elementClass("HTMLMediaElement", [], [["src", "src", "url"], ["autoplay", "autoplay", "boolean"], ["loop", "loop", "boolean"], ["controls", "controls", "boolean"], ["preload"], ["poster", "poster", "url"]], media);
    for (const [name, tag] of [["HTMLVideoElement", "video"], ["HTMLAudioElement", "audio"]]) {
        const Class = { [name]: class extends global.HTMLMediaElement {} }[name];
        elementClasses.set(tag, Class);
        global[name] = Class;
    }
    // Canvas 2D: paths are built here in device space, applying the current
    // transform, and Rust fills and strokes them with tiny-skia. Text is not
    // rasterized; measureText estimates widths from the font size.
    const contexts = new WeakMap();
    function canvasSize(canvas) {
        const read = (name, fallback) => {
            const value = parseInt(canvas.getAttribute(name) ?? "", 10);
            return Number.isFinite(value) && value >= 0 ? value : fallback;
        };
        return [read("width", 300), read("height", 150)];
    }
    function multiply([a, b, c, d, e, f], [a2, b2, c2, d2, e2, f2]) {
        return [a * a2 + c * b2, b * a2 + d * b2, a * c2 + c * d2, b * c2 + d * d2, a * e2 + c * f2 + e, b * e2 + d * f2 + f];
    }
    class CanvasGradient {
        constructor() { this._stops = []; }
        addColorStop(offset, color) { this._stops.push([Number(offset), String(color)]); }
    }
    class CanvasPattern { setTransform() {} }
    class ImageData {
        constructor(dataOrWidth, width, height) {
            if (typeof dataOrWidth === "number") {
                this.width = dataOrWidth >>> 0;
                this.height = width >>> 0;
                this.data = new Uint8ClampedArray(this.width * this.height * 4);
            } else {
                this.data = dataOrWidth;
                this.width = width >>> 0;
                this.height = height ?? (dataOrWidth.length / 4 / this.width);
            }
        }
    }
    class Path2D {
        constructor(path) { this._ops = path instanceof Path2D ? path._ops.slice() : []; }
    }
    for (const name of ["moveTo", "lineTo", "quadraticCurveTo", "bezierCurveTo", "arc", "arcTo", "ellipse", "rect", "roundRect", "closePath"]) {
        Path2D.prototype[name] = function (...args) { this._ops.push([name, args]); };
    }
    class CanvasRenderingContext2D {
        constructor(canvas) {
            this.canvas = canvas;
            this._size = [0, 0];
            this._path = [];
            this._start = null;
            this._current = null;
            this._stack = [];
            this._state = {
                transform: [1, 0, 0, 1, 0, 0], fillStyle: "#000000", strokeStyle: "#000000", lineWidth: 1, lineCap: "butt",
                lineJoin: "miter", globalAlpha: 1, font: "10px sans-serif", textAlign: "start", textBaseline: "alphabetic",
                globalCompositeOperation: "source-over", miterLimit: 10, shadowBlur: 0, shadowColor: "rgba(0, 0, 0, 0)",
                shadowOffsetX: 0, shadowOffsetY: 0, lineDashOffset: 0, imageSmoothingEnabled: true, filter: "none", direction: "inherit",
            };
            this._dash = [];
            this._ensure();
        }
        _ensure() {
            const size = canvasSize(this.canvas);
            if (size[0] !== this._size[0] || size[1] !== this._size[1]) {
                this._size = size;
                this._ready = size[0] > 0 && size[1] > 0 && native.canvasSize(this.canvas[HANDLE], size[0], size[1]);
            }
            return this._ready;
        }
        _point(x, y) {
            const [a, b, c, d, e, f] = this._state.transform;
            return [a * x + c * y + e, b * x + d * y + f];
        }
        _color(style) {
            let value = style;
            if (value instanceof CanvasGradient) value = value._stops.length ? value._stops[Math.floor(value._stops.length / 2)][1] : "transparent";
            if (typeof value !== "string") return null;
            const color = native.cssColor(value);
            if (!color) return null;
            return [color[0], color[1], color[2], color[3] * Math.min(1, Math.max(0, this._state.globalAlpha))];
        }
        _draw(mode, path, style, evenOdd) {
            if (!this._ensure() || !path.length) return;
            const color = mode === 2 ? [0, 0, 0, 1] : this._color(style);
            if (!color || (mode !== 2 && color[3] <= 0)) return;
            const [a, b, c, d] = this._state.transform;
            const scale = Math.sqrt(Math.abs(a * d - b * c)) || 1;
            const caps = { butt: 0, round: 1, square: 2 }, joins = { miter: 0, round: 1, bevel: 2 };
            native.canvasDraw(this.canvas[HANDLE], mode, path, [
                color[0], color[1], color[2], color[3], this._state.lineWidth * scale,
                caps[this._state.lineCap] ?? 0, joins[this._state.lineJoin] ?? 0, evenOdd ? 1 : 0,
            ]);
        }
        // State
        save() { if (this._stack.length < 512) this._stack.push({ ...this._state, transform: this._state.transform.slice() }); }
        restore() { if (this._stack.length) this._state = this._stack.pop(); }
        reset() { this._stack = []; this._path = []; this._size = [0, 0]; this._ensure(); }
        // Transforms
        transform(a, b, c, d, e, f) { this._state.transform = multiply(this._state.transform, [a, b, c, d, e, f].map(Number)); }
        setTransform(a = 1, b = 0, c = 0, d = 1, e = 0, f = 0) {
            if (typeof a === "object" && a) ({ a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 } = a);
            this._state.transform = [a, b, c, d, e, f].map(Number);
        }
        resetTransform() { this._state.transform = [1, 0, 0, 1, 0, 0]; }
        getTransform() { const [a, b, c, d, e, f] = this._state.transform; return { a, b, c, d, e, f, m11: a, m12: b, m21: c, m22: d, m41: e, m42: f, is2D: true }; }
        translate(x, y) { this.transform(1, 0, 0, 1, x, y); }
        scale(x, y) { this.transform(x, 0, 0, y, 0, 0); }
        rotate(angle) { const cos = Math.cos(angle), sin = Math.sin(angle); this.transform(cos, sin, -sin, cos, 0, 0); }
        // Paths
        beginPath() { this._path = []; this._start = null; this._current = null; }
        moveTo(x, y) { const [px, py] = this._point(+x, +y); this._path.push(0, px, py); this._start = this._current = [+x, +y]; }
        lineTo(x, y) {
            if (!this._current) return this.moveTo(x, y);
            const [px, py] = this._point(+x, +y); this._path.push(1, px, py); this._current = [+x, +y];
        }
        quadraticCurveTo(cx, cy, x, y) {
            if (!this._current) this.moveTo(cx, cy);
            this._path.push(2, ...this._point(+cx, +cy), ...this._point(+x, +y)); this._current = [+x, +y];
        }
        bezierCurveTo(c1x, c1y, c2x, c2y, x, y) {
            if (!this._current) this.moveTo(c1x, c1y);
            this._path.push(3, ...this._point(+c1x, +c1y), ...this._point(+c2x, +c2y), ...this._point(+x, +y)); this._current = [+x, +y];
        }
        closePath() { if (this._current) { this._path.push(4); this._current = this._start; } }
        rect(x, y, width, height) {
            this.moveTo(x, y); this.lineTo(+x + +width, y); this.lineTo(+x + +width, +y + +height); this.lineTo(x, +y + +height); this.closePath();
        }
        roundRect(x, y, width, height) { this.rect(x, y, width, height); }
        ellipse(x, y, rx, ry, rotation, start, end, counterclockwise = false) {
            [x, y, rx, ry, rotation, start, end] = [x, y, rx, ry, rotation, start, end].map(Number);
            if (![x, y, rx, ry, start, end].every(Number.isFinite) || rx < 0 || ry < 0) return;
            let sweep = end - start;
            const full = 2 * Math.PI;
            if (!counterclockwise && sweep < 0) sweep = sweep % full + full;
            if (counterclockwise && sweep > 0) sweep = sweep % full - full;
            if (Math.abs(sweep) > full) sweep = Math.sign(sweep) * full;
            const cos = Math.cos(rotation || 0), sin = Math.sin(rotation || 0);
            const at = (angle) => {
                const px = rx * Math.cos(angle), py = ry * Math.sin(angle);
                return [x + px * cos - py * sin, y + px * sin + py * cos];
            };
            const derivative = (angle) => {
                const px = -rx * Math.sin(angle), py = ry * Math.cos(angle);
                return [px * cos - py * sin, px * sin + py * cos];
            };
            const first = at(start);
            if (this._current) this.lineTo(...first); else this.moveTo(...first);
            const segments = Math.max(1, Math.ceil(Math.abs(sweep) / (Math.PI / 2)));
            const step = sweep / segments;
            const k = 4 / 3 * Math.tan(step / 4);
            let angle = start;
            for (let index = 0; index < segments; index++) {
                const next = angle + step;
                const [x0, y0] = at(angle), [x1, y1] = at(next);
                const [dx0, dy0] = derivative(angle), [dx1, dy1] = derivative(next);
                this.bezierCurveTo(x0 + k * dx0, y0 + k * dy0, x1 - k * dx1, y1 - k * dy1, x1, y1);
                angle = next;
            }
        }
        arc(x, y, radius, start, end, counterclockwise = false) { this.ellipse(x, y, radius, radius, 0, start, end, counterclockwise); }
        arcTo(x1, y1) { this.lineTo(x1, y1); }
        _replay(path) {
            const saved = [this._path, this._start, this._current];
            this.beginPath();
            for (const [name, args] of path._ops) this[name](...args);
            const built = this._path;
            [this._path, this._start, this._current] = saved;
            return built;
        }
        fill(pathOrRule, rule) {
            const path = pathOrRule instanceof Path2D ? this._replay(pathOrRule) : this._path;
            const fillRule = pathOrRule instanceof Path2D ? rule : pathOrRule;
            this._draw(0, path, this._state.fillStyle, fillRule === "evenodd");
        }
        stroke(path) { this._draw(1, path instanceof Path2D ? this._replay(path) : this._path, this._state.strokeStyle, false); }
        clip() {}
        isPointInPath() { return false; }
        isPointInStroke() { return false; }
        // Rectangles
        _rectPath(x, y, width, height) {
            const saved = [this._path, this._start, this._current];
            this.beginPath(); this.rect(x, y, width, height);
            const built = this._path;
            [this._path, this._start, this._current] = saved;
            return built;
        }
        fillRect(x, y, width, height) { this._draw(0, this._rectPath(x, y, width, height), this._state.fillStyle, false); }
        strokeRect(x, y, width, height) { this._draw(1, this._rectPath(x, y, width, height), this._state.strokeStyle, false); }
        clearRect(x, y, width, height) { this._draw(2, this._rectPath(x, y, width, height), null, false); }
        // Styles
        createLinearGradient() { return new CanvasGradient(); }
        createRadialGradient() { return new CanvasGradient(); }
        createConicGradient() { return new CanvasGradient(); }
        createPattern() { return new CanvasPattern(); }
        setLineDash(segments) { this._dash = Array.from(segments ?? [], Number); }
        getLineDash() { return this._dash.slice(); }
        // Text: measured, not drawn.
        fillText() {}
        strokeText() {}
        measureText(text) {
            const size = parseFloat(/(\d+(?:\.\d+)?)px/.exec(this._state.font)?.[1] ?? "10");
            const width = String(text).length * size * 0.55;
            return { width, actualBoundingBoxLeft: 0, actualBoundingBoxRight: width, actualBoundingBoxAscent: size * 0.8, actualBoundingBoxDescent: size * 0.2, fontBoundingBoxAscent: size * 0.8, fontBoundingBoxDescent: size * 0.2 };
        }
        // Pixels
        createImageData(width, height) {
            if (width instanceof ImageData) return new ImageData(width.width, width.height);
            return new ImageData(Math.abs(width | 0), Math.abs(height | 0));
        }
        getImageData(x, y, width, height) {
            width = Math.abs(width | 0); height = Math.abs(height | 0);
            const image = new ImageData(width, height);
            if (this._ensure()) {
                const hex = native.canvasRead(this.canvas[HANDLE], x | 0, y | 0, width, height);
                if (hex) image.data.set(fromHex(hex));
            }
            return image;
        }
        putImageData(image, x, y) {
            if (!this._ensure() || !(image instanceof ImageData)) return;
            native.canvasWrite(this.canvas[HANDLE], toHex(image.data), x | 0, y | 0, image.width);
        }
        drawImage(source, ...args) {
            // Only other canvases are copied, pixel by pixel.
            if (!(source instanceof global.HTMLCanvasElement) || !this._ensure()) return;
            const context = contexts.get(source);
            if (!context || !context._ensure()) return;
            const [sw, sh] = context._size;
            const [dx, dy] = args.length >= 2 ? [args.length >= 8 ? args[4] : args[0], args.length >= 8 ? args[5] : args[1]] : [0, 0];
            const [tx, ty] = this._point(+dx, +dy);
            this.putImageData(context.getImageData(0, 0, sw, sh), Math.round(tx), Math.round(ty));
        }
    }
    const contextProperties = ["fillStyle", "strokeStyle", "lineWidth", "lineCap", "lineJoin", "globalAlpha", "font", "textAlign",
        "textBaseline", "globalCompositeOperation", "miterLimit", "shadowBlur", "shadowColor", "shadowOffsetX", "shadowOffsetY",
        "lineDashOffset", "imageSmoothingEnabled", "filter", "direction"];
    for (const key of contextProperties) {
        Object.defineProperty(CanvasRenderingContext2D.prototype, key, {
            get() { return this._state[key]; },
            set(value) { this._state[key] = key === "lineWidth" || key === "globalAlpha" ? (Number.isFinite(+value) && +value >= 0 ? +value : this._state[key]) : value; },
            configurable: true,
        });
    }
    elementClass("HTMLCanvasElement", ["canvas"], [["width", "width", "number"], ["height", "height", "number"]], {
        get width() { return canvasSize(this)[0]; },
        set width(value) { this.setAttribute("width", String(Math.max(0, value | 0))); contexts.get(this)?._ensure(); },
        get height() { return canvasSize(this)[1]; },
        set height(value) { this.setAttribute("height", String(Math.max(0, value | 0))); contexts.get(this)?._ensure(); },
        getContext(type) {
            if (String(type) !== "2d") return null;
            let context = contexts.get(this);
            if (!context) {
                context = new CanvasRenderingContext2D(this);
                contexts.set(this, context);
            }
            return context;
        },
        toDataURL() {
            const context = contexts.get(this);
            const png = context?._ensure() ? native.canvasPng(this[HANDLE]) : null;
            return png ? "data:image/png;base64," + png : "data:,";
        },
        toBlob(callback) { setTimeout(() => callback(null), 0); },
    });
    Object.assign(global, { CanvasRenderingContext2D, CanvasGradient, CanvasPattern, ImageData, Path2D });
    elementClass("HTMLBodyElement", ["body"]);
    elementClass("HTMLHeadElement", ["head"]);
    elementClass("HTMLHtmlElement", ["html"]);
    elementClass("HTMLDivElement", ["div"]);
    elementClass("HTMLSpanElement", ["span"]);
    elementClass("HTMLParagraphElement", ["p"]);
    elementClass("HTMLUListElement", ["ul"]);
    elementClass("HTMLOListElement", ["ol"]);
    elementClass("HTMLLIElement", ["li"]);
    elementClass("HTMLTableElement", ["table"]);
    elementClass("HTMLTableRowElement", ["tr"]);
    elementClass("HTMLTableCellElement", ["td", "th"]);
    elementClass("HTMLHeadingElement", ["h1", "h2", "h3", "h4", "h5", "h6"]);
    elementClass("HTMLPictureElement", ["picture"]);
    elementClass("HTMLSourceElement", ["source"], [["src", "src", "url"], ["srcset"], ["type"], ["media"], ["sizes"]]);
    elementClass("HTMLBRElement", ["br"]);
    elementClass("HTMLHRElement", ["hr"]);
    elementClass("HTMLTitleElement", ["title"], [], { get text() { return this.textContent; }, set text(value) { this.textContent = value; } });
    elementClass("HTMLDialogElement", ["dialog"], [["open", "open", "boolean"]], {
        show() { this.open = true; },
        showModal() { this.open = true; },
        close() { this.open = false; },
    });
    class SVGElement extends Element {
        get style() { return Object.getOwnPropertyDescriptor(HTMLElement.prototype, "style").get.call(this); }
        get dataset() { return Object.getOwnPropertyDescriptor(HTMLElement.prototype, "dataset").get.call(this); }
        get className() { return { baseVal: this.getAttribute("class") ?? "", animVal: this.getAttribute("class") ?? "" }; }
        set className(value) { setAttr(this, "class", value); }
        getBBox() { const rect = this.getBoundingClientRect(); return { x: 0, y: 0, width: rect.width, height: rect.height }; }
    }
    class SVGSVGElement extends SVGElement {}
    for (const tag of ["svg"]) elementClasses.set(tag, SVGSVGElement);
    for (const tag of ["path", "g", "use", "symbol", "defs", "circle", "rect", "line", "polygon", "polyline", "ellipse", "lineargradient", "radialgradient", "stop", "clippath", "mask", "text", "tspan"]) {
        elementClasses.set(tag, SVGElement);
    }

    class DocumentFragment extends Node {
        constructor() {
            super();
            const handle = native.create("apollo-fragment");
            if (handle == null) throw new DOMException("Limite de nós atingido.", "QuotaExceededError");
            fragments.add(handle);
            Object.defineProperty(this, HANDLE, { value: handle });
            wrappers.set(handle, this);
        }
        get nodeType() { return 11; }
        get nodeName() { return "#document-fragment"; }
        get parentNode() { return null; }
        getElementById(id) { return this.querySelector("#" + escapeName(id)); }
        get innerHTML() { return native.html(this[HANDLE]); }
    }
    mixin(DocumentFragment, ParentNode);

    class DOMRect {
        constructor(x = 0, y = 0, width = 0, height = 0) {
            this.x = x; this.y = y; this.width = width; this.height = height;
        }
        get left() { return Math.min(this.x, this.x + this.width); }
        get top() { return Math.min(this.y, this.y + this.height); }
        get right() { return Math.max(this.x, this.x + this.width); }
        get bottom() { return Math.max(this.y, this.y + this.height); }
        toJSON() { return { x: this.x, y: this.y, width: this.width, height: this.height, top: this.top, left: this.left, right: this.right, bottom: this.bottom }; }
        static fromRect(rect = {}) { return new DOMRect(rect.x, rect.y, rect.width, rect.height); }
    }

    // ------------------------------------------------------------ document

    class Document extends Node {
        get nodeType() { return 9; }
        get nodeName() { return "#document"; }
        get documentElement() { return this.firstElementChild; }
        get head() { return this.querySelector("head") ?? this.body; }
        get body() { return this.querySelector("body") ?? this.documentElement; }
        get title() { return (this.querySelector("title")?.textContent ?? "").trim(); }
        set title(value) {
            let title = this.querySelector("title");
            if (!title && this.head) title = this.head.appendChild(this.createElement("title"));
            if (title) title.textContent = value;
        }
        get readyState() { return readyState; }
        get URL() { return location.href; }
        get documentURI() { return location.href; }
        get location() { return location; }
        set location(value) { location.href = value; }
        get referrer() { return ""; }
        get domain() { return location.hostname; }
        get defaultView() { return window; }
        get currentScript() { return currentScript; }
        get characterSet() { return "UTF-8"; }
        get charset() { return "UTF-8"; }
        get inputEncoding() { return "UTF-8"; }
        get contentType() { return "text/html"; }
        get compatMode() { return "CSS1Compat"; }
        get doctype() { return { name: "html", publicId: "", systemId: "" }; }
        get hidden() { return false; }
        get visibilityState() { return "visible"; }
        get activeElement() { return activeElement && activeElement.isConnected ? activeElement : this.body; }
        get scrollingElement() { return this.documentElement; }
        get fullscreenElement() { return null; }
        get fullscreenEnabled() { return false; }
        get images() { return this.querySelectorAll("img"); }
        get links() { return this.querySelectorAll("a[href], area[href]"); }
        get forms() { return this.querySelectorAll("form"); }
        get scripts() { return this.querySelectorAll("script"); }
        get styleSheets() {
            return Array.from(this.querySelectorAll("style, link[rel~=stylesheet]"), (element) => element.sheet).filter(Boolean);
        }
        get adoptedStyleSheets() { return adoptedSheets.slice(); }
        set adoptedStyleSheets(list) {
            adoptedSheets = Array.from(list ?? []).filter((sheet) => sheet instanceof CSSStyleSheet);
            syncAdopted();
        }
        get fonts() { return fonts; }
        get cookie() { return cookies.read(); }
        set cookie(value) { cookies.write(String(value)); }
        get lastModified() { return new Date().toUTCString(); }
        get implementation() {
            return {
                createHTMLDocument: (title) => {
                    const doc = makeDocument("", null, true);
                    if (title != null) doc.title = String(title);
                    return doc;
                },
                createDocument: (_ns, qualifiedName) => makeDocument("", qualifiedName || null, false),
                hasFeature: () => true,
            };
        }
        hasFocus() { return true; }
        getElementById(id) { return wrap(native.byId(String(id))); }
        getElementsByName(name) { return this.querySelectorAll(`[name="${String(name).replace(/"/g, '\\"')}"]`); }
        createElement(name) {
            const handle = native.create(String(name));
            if (handle == null) throw new DOMException(`Nome de elemento inválido: ${name}`, "InvalidCharacterError");
            return wrap(handle);
        }
        createElementNS(_, name) { return this.createElement(String(name).replace(/^.*:/, "")); }
        createTextNode(value) { return new Text(value); }
        createComment(value) {
            const handle = native.createText("");
            if (handle == null) throw new DOMException("Limite de nós atingido.", "QuotaExceededError");
            comments.set(handle, String(value ?? ""));
            return wrap(handle);
        }
        createDocumentFragment() { return new DocumentFragment(); }
        createEvent(kind) {
            const event = new (String(kind).startsWith("Mouse") ? MouseEvent : String(kind).startsWith("Custom") ? CustomEvent : Event)("");
            return event;
        }
        createRange() {
            return {
                selectNodeContents() {}, setStart() {}, setEnd() {}, collapse() {}, getBoundingClientRect: () => new DOMRect(),
                createContextualFragment: (html) => { const fragment = new DocumentFragment(); for (const node of fragmentNodes(String(html))) fragment.appendChild(node); return fragment; },
            };
        }
        createTreeWalker(root, whatToShow, filter) { return new TreeWalker(root, whatToShow, filter); }
        createNodeIterator(root, whatToShow, filter) { return new NodeIterator(root, whatToShow, filter); }
        importNode(node, deep) { return node.cloneNode(deep); }
        adoptNode(node) { if (node.parentNode) removeNode(node); return node; }
        getSelection() { return window.getSelection(); }
        elementFromPoint(x, y) { return wrap(native.hit(Math.round(x), Math.round(y + scrollY))); }
        elementsFromPoint(x, y) { const element = this.elementFromPoint(x, y); return element ? [element] : []; }
        write(...parts) {
            const html = parts.join("");
            if (readyState !== "loading" || !currentScript?.parentNode) return;
            const parent = currentScript.parentNode;
            const next = currentScript.nextSibling;
            for (const node of fragmentNodes(html)) insertNode(parent, node, next);
        }
        writeln(...parts) { this.write(...parts, "\n"); }
        open() { return this; }
        close() {}
        execCommand() { return false; }
        queryCommandSupported() { return false; }
        exitFullscreen() { return Promise.resolve(); }
    }
    // CSSOM. Rules scripts insert reach layout through the document, which
    // exports them in place of the <style> text; the DOM scripts see keeps
    // its text, as in browsers.
    function splitRules(css) {
        const rules = [];
        let depth = 0, start = 0, quote = null;
        const text = String(css).replace(/\/\*[\s\S]*?\*\//g, "");
        for (let index = 0; index < text.length; index++) {
            const ch = text[index];
            if (quote) { if (ch === quote && text[index - 1] !== "\\") quote = null; continue; }
            if (ch === "\"" || ch === "'") quote = ch;
            else if (ch === "{") depth++;
            else if (ch === "}" && depth > 0 && --depth === 0) { rules.push(text.slice(start, index + 1).trim()); start = index + 1; }
            else if (ch === ";" && depth === 0) { const rule = text.slice(start, index + 1).trim(); if (rule.startsWith("@")) rules.push(rule); start = index + 1; }
        }
        return rules.filter(Boolean);
    }
    class CSSRule {
        constructor(text, sheet) {
            this.cssText = text;
            this.parentStyleSheet = sheet;
            const head = text.slice(0, text.indexOf("{")).trim();
            this.type = text.startsWith("@media") ? 4 : text.startsWith("@font-face") ? 5 : text.startsWith("@keyframes") ? 7 : text.startsWith("@import") ? 3 : text.startsWith("@") ? 0 : 1;
            if (this.type === 1) this.selectorText = head;
            if (this.type === 4) this.media = { mediaText: head.replace(/^@media\s*/, "") };
            this.style = { cssText: text.slice(text.indexOf("{") + 1, text.lastIndexOf("}")).trim(), getPropertyValue: () => "" };
        }
    }
    Object.assign(CSSRule, { STYLE_RULE: 1, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5, KEYFRAMES_RULE: 7 });
    const MAX_SHEET_RULES = 65536;
    class CSSStyleSheet {
        constructor(options = {}, owner = null) {
            this.ownerNode = owner;
            this.disabled = false;
            this.media = { mediaText: options.media ?? "" };
            this.href = null;
            this.type = "text/css";
            this._rules = owner ? splitRules(owner.textContent) : [];
            this._edited = false;
        }
        get cssRules() { return this._rules.map((text) => new CSSRule(text, this)); }
        get rules() { return this.cssRules; }
        insertRule(rule, index = 0) {
            const text = String(rule).trim();
            if (!text || !/[{;]/.test(text)) throw new DOMException("Regra CSS inválida.", "SyntaxError");
            if (index < 0 || index > this._rules.length) throw new DOMException("Índice fora do intervalo.", "IndexSizeError");
            if (this._rules.length >= MAX_SHEET_RULES) throw new DOMException("Regras demais.", "QuotaExceededError");
            this._rules.splice(index, 0, text);
            this._sync();
            return index;
        }
        addRule(selector, style, index = this._rules.length) { this.insertRule(`${selector} { ${style} }`, index); return -1; }
        deleteRule(index) {
            if (index < 0 || index >= this._rules.length) throw new DOMException("Índice fora do intervalo.", "IndexSizeError");
            this._rules.splice(index, 1);
            this._sync();
        }
        removeRule(index) { this.deleteRule(index); }
        replaceSync(text) { this._rules = splitRules(text); this._sync(); }
        replace(text) { this.replaceSync(text); return NativePromise.resolve(this); }
        // Libraries insert rules one at a time, thousands per page: the CSS
        // goes to the document once, after the current task's code.
        _sync() {
            this._edited = true;
            dirtySheets.add(this);
            if (!sheetFlush) {
                sheetFlush = true;
                microtask(flushSheets);
            }
        }
    }
    const dirtySheets = new Set();
    let sheetFlush = false;
    function flushSheets() {
        sheetFlush = false;
        let adopted = false;
        for (const sheet of dirtySheets) {
            if (sheet.ownerNode) native.setSheet(sheet.ownerNode[HANDLE], sheet._rules.join("\n"));
            else adopted ||= adoptedSheets.includes(sheet);
        }
        dirtySheets.clear();
        if (adopted) syncAdopted();
    }
    const sheets = new WeakMap();
    function sheetOf(element) {
        if (!element.isConnected) return null;
        let sheet = sheets.get(element);
        if (!sheet) {
            sheet = new CSSStyleSheet({}, element.localName === "style" ? element : null);
            if (element.localName === "link") sheet.href = element.href;
            sheets.set(element, sheet);
        } else if (element.localName === "style" && !sheet._edited) {
            sheet._rules = splitRules(element.textContent);
        }
        return sheet;
    }
    let adoptedSheets = [];
    function syncAdopted() { native.setAdopted(adoptedSheets.map((sheet) => sheet._rules.join("\n")).join("\n")); }
    Object.assign(global, { CSSStyleSheet, CSSRule });

    // Decorated text fields put the <input> over an outline drawn by other
    // elements. Layout here stacks them instead, so a click on the outline
    // goes to the one text field of the small group around it.
    const FIELD_SELECTOR = "textarea, input:not([type]), input[type=text], input[type=email], input[type=password], input[type=search], input[type=tel], input[type=url], input[type=number]";
    function fieldUnder(target) {
        let node = target;
        for (let depth = 0; node && node.localName !== "body" && depth < 4; depth++, node = node.parentElement) {
            if (node.querySelector("a[href], button, select")) return null;
            const fields = node.querySelectorAll(FIELD_SELECTOR);
            if (fields.length === 1) return fields[0];
            if (fields.length > 1) return null;
        }
        return null;
    }

    // DOM traversal: NodeFilter, TreeWalker and NodeIterator.
    const NodeFilter = Object.freeze({
        FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 0x1, SHOW_ATTRIBUTE: 0x2,
        SHOW_TEXT: 0x4, SHOW_CDATA_SECTION: 0x8, SHOW_PROCESSING_INSTRUCTION: 0x40, SHOW_COMMENT: 0x80, SHOW_DOCUMENT: 0x100,
        SHOW_DOCUMENT_TYPE: 0x200, SHOW_DOCUMENT_FRAGMENT: 0x400,
    });
    function acceptNode(walker, node) {
        if (!((walker.whatToShow >>> 0) & (1 << (node.nodeType - 1)))) return NodeFilter.FILTER_SKIP;
        const filter = walker.filter;
        if (!filter) return NodeFilter.FILTER_ACCEPT;
        const result = typeof filter === "function" ? filter.call(undefined, node) : filter.acceptNode(node);
        return Number(result) || NodeFilter.FILTER_SKIP;
    }
    class TreeWalker {
        constructor(root, whatToShow = NodeFilter.SHOW_ALL, filter = null) {
            this.root = root;
            this.whatToShow = whatToShow >>> 0;
            this.filter = filter;
            this.currentNode = root;
        }
        parentNode() {
            let node = this.currentNode;
            while (node && node !== this.root) {
                node = node.parentNode;
                if (node && acceptNode(this, node) === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
            return null;
        }
        _child(first) {
            let node = first ? this.currentNode.firstChild : this.currentNode.lastChild;
            while (node) {
                const result = acceptNode(this, node);
                if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                if (result === NodeFilter.FILTER_SKIP) {
                    const child = first ? node.firstChild : node.lastChild;
                    if (child) { node = child; continue; }
                }
                while (node) {
                    const sibling = first ? node.nextSibling : node.previousSibling;
                    if (sibling) { node = sibling; break; }
                    const parent = node.parentNode;
                    if (!parent || parent === this.root || parent === this.currentNode) return null;
                    node = parent;
                }
            }
            return null;
        }
        firstChild() { return this._child(true); }
        lastChild() { return this._child(false); }
        _sibling(next) {
            let node = this.currentNode;
            if (node === this.root) return null;
            for (;;) {
                let sibling = next ? node.nextSibling : node.previousSibling;
                while (sibling) {
                    node = sibling;
                    const result = acceptNode(this, node);
                    if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                    sibling = next ? node.firstChild : node.lastChild;
                    if (result === NodeFilter.FILTER_REJECT || !sibling) sibling = next ? node.nextSibling : node.previousSibling;
                }
                node = node.parentNode;
                if (!node || node === this.root || acceptNode(this, node) === NodeFilter.FILTER_ACCEPT) return null;
            }
        }
        nextSibling() { return this._sibling(true); }
        previousSibling() { return this._sibling(false); }
        nextNode() {
            let node = this.currentNode;
            let result = NodeFilter.FILTER_ACCEPT;
            for (let steps = 0; steps < 1 << 20; steps++) {
                if (result !== NodeFilter.FILTER_REJECT && node.firstChild) {
                    node = node.firstChild;
                } else {
                    let next = null;
                    while (node && node !== this.root) {
                        if (node.nextSibling) { next = node.nextSibling; break; }
                        node = node.parentNode;
                    }
                    if (!next) return null;
                    node = next;
                }
                result = acceptNode(this, node);
                if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
            return null;
        }
        previousNode() {
            let node = this.currentNode;
            while (node && node !== this.root) {
                let sibling = node.previousSibling;
                while (sibling) {
                    node = sibling;
                    let result = acceptNode(this, node);
                    while (result !== NodeFilter.FILTER_REJECT && node.lastChild) {
                        node = node.lastChild;
                        result = acceptNode(this, node);
                    }
                    if (result === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
                    sibling = node.previousSibling;
                }
                if (node === this.root || !node.parentNode) return null;
                node = node.parentNode;
                if (acceptNode(this, node) === NodeFilter.FILTER_ACCEPT) return (this.currentNode = node);
            }
            return null;
        }
    }
    class NodeIterator {
        constructor(root, whatToShow = NodeFilter.SHOW_ALL, filter = null) {
            this._walker = new TreeWalker(root, whatToShow, null);
            this.root = root;
            this.whatToShow = whatToShow >>> 0;
            this.filter = filter;
            this._started = false;
        }
        get referenceNode() { return this._walker.currentNode; }
        nextNode() {
            for (;;) {
                const node = this._started ? this._walker.nextNode() : (this._started = true, this.root);
                if (!node) return null;
                if (acceptNode(this, node) === NodeFilter.FILTER_ACCEPT) return node;
            }
        }
        previousNode() {
            for (;;) {
                const node = this._walker.previousNode();
                if (!node) return null;
                if (acceptNode(this, node) === NodeFilter.FILTER_ACCEPT) return node;
            }
        }
        detach() {}
    }
    Object.assign(global, { NodeFilter, TreeWalker, NodeIterator });

    mixin(Document, ParentNode);
    defineHandlers(Document.prototype);

    const document = wrap(0);
    const fonts = Object.assign(new EventTarget(), {
        ready: Promise.resolve(),
        status: "loaded",
        check: () => true,
        load: () => Promise.resolve([]),
        add() {},
        forEach() {},
        has: () => false,
    });

    // ------------------------------------------------------------ URLs

    function parseURL(input, base) {
        const parts = native.url(String(input), base === undefined ? null : String(base));
        if (parts == null) return null;
        return parts;
    }
    function resolveURL(value) {
        const parts = parseURL(value, location.href);
        return parts ? parts[0] : String(value);
    }

    class URLSearchParams {
        constructor(init = "") {
            this._list = [];
            if (init instanceof URLSearchParams) this._list = init._list.map((pair) => pair.slice());
            else if (typeof init === "object" && init !== null) {
                const entries = Symbol.iterator in init ? Array.from(init) : Object.entries(init);
                for (const [key, value] of entries) this._list.push([String(key), String(value)]);
            } else {
                const text = String(init).replace(/^\?/, "");
                for (const part of text.split("&")) {
                    if (!part) continue;
                    const index = part.indexOf("=");
                    const decode = (value) => { try { return decodeURIComponent(value.replace(/\+/g, " ")); } catch (_) { return value; } };
                    this._list.push(index < 0 ? [decode(part), ""] : [decode(part.slice(0, index)), decode(part.slice(index + 1))]);
                }
            }
            this._owner = null;
        }
        _update() { if (this._owner) this._owner._setSearch(this.toString()); }
        append(key, value) { this._list.push([String(key), String(value)]); this._update(); }
        delete(key) { this._list = this._list.filter(([name]) => name !== String(key)); this._update(); }
        get(key) { return this._list.find(([name]) => name === String(key))?.[1] ?? null; }
        getAll(key) { return this._list.filter(([name]) => name === String(key)).map(([, value]) => value); }
        has(key) { return this._list.some(([name]) => name === String(key)); }
        set(key, value) {
            const index = this._list.findIndex(([name]) => name === String(key));
            if (index < 0) this._list.push([String(key), String(value)]);
            else {
                this._list[index][1] = String(value);
                this._list = this._list.filter(([name], position) => name !== String(key) || position === index);
            }
            this._update();
        }
        sort() { this._list.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)); this._update(); }
        forEach(callback, self) { for (const [key, value] of this._list) callback.call(self, value, key, this); }
        keys() { return this._list.map(([key]) => key)[Symbol.iterator](); }
        values() { return this._list.map(([, value]) => value)[Symbol.iterator](); }
        entries() { return this._list.map((pair) => pair.slice())[Symbol.iterator](); }
        [Symbol.iterator]() { return this.entries(); }
        get size() { return this._list.length; }
        toString() {
            const encode = (value) => encodeURIComponent(value).replace(/%20/g, "+").replace(/[!'()~]/g, (ch) => "%" + ch.charCodeAt(0).toString(16).toUpperCase());
            return this._list.map(([key, value]) => `${encode(key)}=${encode(value)}`).join("&");
        }
    }

    const URL_FIELDS = ["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash", "origin"];
    class URL {
        constructor(input, base) {
            const parts = parseURL(input, base);
            if (parts == null) throw new TypeError(`URL inválida: ${input}`);
            this._parts = parts;
            this._params = null;
        }
        static canParse(input, base) { return parseURL(input, base) != null; }
        static parse(input, base) { try { return new URL(input, base); } catch (_) { return null; } }
        static createObjectURL(object) {
            const url = `blob:${location.origin}/${crypto.randomUUID()}`;
            if (object instanceof Blob && blobURLs.size < 1024) blobURLs.set(url, object);
            return url;
        }
        static revokeObjectURL(url) { blobURLs.delete(String(url)); }
        _field(name) { return this._parts[URL_FIELDS.indexOf(name)]; }
        _rebuild(changes) {
            const current = Object.fromEntries(URL_FIELDS.map((name) => [name, this._field(name)]));
            Object.assign(current, changes);
            const auth = current.username ? current.username + (current.password ? ":" + current.password : "") + "@" : "";
            const host = changes.hostname !== undefined || changes.port !== undefined
                ? current.hostname + (current.port ? ":" + current.port : "") : current.host;
            const search = current.search && !current.search.startsWith("?") ? "?" + current.search : current.search;
            const hash = current.hash && !current.hash.startsWith("#") ? "#" + current.hash : current.hash;
            const parts = parseURL(`${current.protocol}//${auth}${host}${current.pathname}${search}${hash}`);
            if (parts) this._parts = parts;
        }
        _setSearch(search) { this._rebuild({ search: search ? "?" + search : "" }); }
        get href() { return this._field("href"); }
        set href(value) { const parts = parseURL(value); if (parts == null) throw new TypeError("URL inválida."); this._parts = parts; this._params = null; }
        get protocol() { return this._field("protocol"); }
        set protocol(value) { this._rebuild({ protocol: String(value).replace(/:?$/, ":") }); }
        get username() { return this._field("username"); }
        get password() { return this._field("password"); }
        get host() { return this._field("host"); }
        set host(value) { this._rebuild({ host: String(value) }); }
        get hostname() { return this._field("hostname"); }
        set hostname(value) { this._rebuild({ hostname: String(value) }); }
        get port() { return this._field("port"); }
        set port(value) { this._rebuild({ port: String(value) }); }
        get pathname() { return this._field("pathname"); }
        set pathname(value) { this._rebuild({ pathname: String(value).startsWith("/") ? String(value) : "/" + value }); }
        get search() { return this._field("search"); }
        set search(value) { this._rebuild({ search: String(value) }); this._params = null; }
        get hash() { return this._field("hash"); }
        set hash(value) { this._rebuild({ hash: String(value) }); }
        get origin() { return this._field("origin"); }
        get searchParams() {
            if (!this._params) {
                this._params = new URLSearchParams(this.search);
                this._params._owner = this;
            }
            return this._params;
        }
        toString() { return this.href; }
        toJSON() { return this.href; }
    }

    // --------------------------------------------------- location, history

    let currentURL = new URL(config.url);
    const location = {
        get href() { return currentURL.href; },
        set href(value) { navigate(value); },
        get protocol() { return currentURL.protocol; },
        get host() { return currentURL.host; },
        get hostname() { return currentURL.hostname; },
        get port() { return currentURL.port; },
        get pathname() { return currentURL.pathname; },
        set pathname(value) { const url = new URL(currentURL.href); url.pathname = value; navigate(url.href); },
        get search() { return currentURL.search; },
        set search(value) { const url = new URL(currentURL.href); url.search = value; navigate(url.href); },
        get hash() { return currentURL.hash; },
        set hash(value) {
            const old = currentURL.href;
            const url = new URL(currentURL.href);
            url.hash = value;
            if (url.href === old) return;
            currentURL = url;
            native.effect("url", currentURL.href);
            setTimeout(() => window.dispatchEvent(new HashChangeEvent("hashchange", { oldURL: old, newURL: currentURL.href })), 0);
        },
        get origin() { return currentURL.origin; },
        get ancestorOrigins() { return []; },
        assign(value) { navigate(value); },
        replace(value) { navigate(value); },
        reload() { native.effect("navigate", currentURL.href); },
        toString() { return currentURL.href; },
    };
    function navigate(value) {
        const target = new URL(String(value), currentURL.href);
        if (target.href.split("#")[0] === currentURL.href.split("#")[0] && target.hash) {
            location.hash = target.hash;
            return;
        }
        if (target.protocol === "javascript:") return;
        native.effect("navigate", target.href);
    }
    let historyState = null;
    let historyLength = 1;
    const history = {
        get length() { return historyLength; },
        get state() { return historyState; },
        get scrollRestoration() { return "auto"; },
        set scrollRestoration(_) {},
        pushState(state, _, url) { historyLength++; this.replaceState(state, _, url); },
        replaceState(state, _, url) {
            historyState = state ?? null;
            if (url === undefined || url === null) return;
            const target = new URL(String(url), currentURL.href);
            if (target.origin !== currentURL.origin) throw new DOMException("Origem diferente.", "SecurityError");
            currentURL = target;
            native.effect("url", currentURL.href);
        },
        back() { native.effect("history", "-1"); },
        forward() { native.effect("history", "1"); },
        go(delta) { native.effect("history", String(Number(delta) || 0)); },
    };

    // -------------------------------------------------- cookies and storage

    const cookies = {
        jar: new Map(),
        load(text) {
            for (const part of String(text ?? "").split(";")) {
                const index = part.indexOf("=");
                if (index > 0) this.jar.set(part.slice(0, index).trim(), part.slice(index + 1).trim());
            }
        },
        read() { return Array.from(this.jar, ([name, value]) => `${name}=${value}`).join("; "); },
        write(text) {
            if (text.length > 4096) return;
            const [pair, ...attributes] = text.split(";");
            const index = pair.indexOf("=");
            const name = (index < 0 ? "" : pair.slice(0, index)).trim();
            const value = (index < 0 ? pair : pair.slice(index + 1)).trim();
            let expired = false;
            for (const attribute of attributes) {
                const [key, raw] = attribute.split("=").map((piece) => (piece ?? "").trim());
                if (key.toLowerCase() === "max-age" && Number(raw) <= 0) expired = true;
                if (key.toLowerCase() === "expires" && Date.parse(raw) < Date.now()) expired = true;
            }
            if (expired) this.jar.delete(name);
            else if (this.jar.size < 180 || this.jar.has(name)) this.jar.set(name, value);
            else return;
            native.effect("cookie", text);
        },
    };
    cookies.load(config.cookies);

    const STORAGE_QUOTA = 5 * 1024 * 1024;
    function makeStorage(initial, persistent) {
        const items = new Map(Object.entries(initial ?? {}));
        let bytes = 0;
        for (const [key, value] of items) bytes += key.length + value.length;
        const api = {
            get length() { return items.size; },
            key(index) { return Array.from(items.keys())[index] ?? null; },
            getItem(key) { return items.has(String(key)) ? items.get(String(key)) : null; },
            setItem(key, value) {
                key = String(key); value = String(value);
                const old = items.get(key);
                const next = bytes - (old === undefined ? 0 : key.length + old.length) + key.length + value.length;
                if (next > STORAGE_QUOTA) throw new DOMException("Cota de armazenamento excedida.", "QuotaExceededError");
                bytes = next;
                items.set(key, value);
                if (persistent) native.effect("storage", JSON.stringify([key, value]));
            },
            removeItem(key) {
                key = String(key);
                if (!items.has(key)) return;
                bytes -= key.length + items.get(key).length;
                items.delete(key);
                if (persistent) native.effect("storage", JSON.stringify([key, null]));
            },
            clear() {
                items.clear();
                bytes = 0;
                if (persistent) native.effect("storage", "null");
            },
        };
        return new Proxy(api, {
            get(target, key) {
                if (typeof key === "symbol" || key in target) return target[key];
                return target.getItem(key) ?? undefined;
            },
            set(target, key, value) { if (typeof key !== "symbol") target.setItem(key, value); return true; },
            deleteProperty(target, key) { target.removeItem(key); return true; },
            has(target, key) { return key in target || items.has(String(key)); },
            ownKeys() { return Array.from(items.keys()); },
            getOwnPropertyDescriptor(target, key) {
                return items.has(String(key)) ? { value: items.get(String(key)), writable: true, enumerable: true, configurable: true } : undefined;
            },
        });
    }
    const localStorage = makeStorage(config.storage, true);
    const sessionStorage = makeStorage({}, false);

    // ---------------------------------------------------------- timers

    const timers = new Map();
    const nativeTimers = new Map();
    let nextTimer = 1;
    function startTimer(callback, delay, args, repeat) {
        if (typeof callback === "string") {
            const source = callback;
            callback = () => (0, eval)(source);
        }
        if (typeof callback !== "function") return 0;
        const ms = Math.trunc(Math.max(0, Math.min(60000, Number(delay) || 0)));
        const id = nextTimer++;
        const nativeId = native.schedule(repeat ? Math.max(ms, 16) : ms);
        if (nativeId === 0) return 0;
        timers.set(id, { callback, args, repeat: repeat ? Math.max(ms, 16) : 0, nativeId });
        nativeTimers.set(nativeId, id);
        return id;
    }
    function stopTimer(value) {
        const id = Number(value);
        const timer = timers.get(id);
        if (!timer) return;
        timers.delete(id);
        nativeTimers.delete(timer.nativeId);
        native.cancel(timer.nativeId);
    }
    function fireTimer(nativeId) {
        const id = nativeTimers.get(nativeId);
        nativeTimers.delete(nativeId);
        const timer = timers.get(id);
        if (!timer) return;
        if (timer.repeat) {
            timer.nativeId = native.schedule(timer.repeat);
            if (timer.nativeId === 0) timers.delete(id);
            else nativeTimers.set(timer.nativeId, id);
        } else timers.delete(id);
        guard(timer.callback, global, timer.args);
    }
    const frames = new Map();
    let nextFrame = 1;
    let frameTimer = 0;
    function requestAnimationFrame(callback) {
        if (typeof callback !== "function") throw new TypeError("Callback inválido.");
        const id = nextFrame++;
        if (frames.size < 256) frames.set(id, callback);
        if (!frameTimer) {
            frameTimer = startTimer(() => {
                frameTimer = 0;
                const due = Array.from(frames);
                frames.clear();
                const now = performance.now();
                for (const [, callback] of due) guard(callback, global, [now]);
            }, 50, [], false);
        }
        return id;
    }

    // ----------------------------------------------------- network requests

    const pending = new Map();
    function request(details, callbacks) {
        const id = native.request(JSON.stringify(details));
        if (!id) return false;
        pending.set(id, callbacks);
        return true;
    }

    class Headers {
        constructor(init) {
            this._map = new Map();
            if (init instanceof Headers) for (const [key, value] of init) this.append(key, value);
            else if (Array.isArray(init)) for (const [key, value] of init) this.append(key, value);
            else if (init && typeof init === "object") for (const key of Object.keys(init)) this.append(key, init[key]);
        }
        append(key, value) {
            key = String(key).toLowerCase();
            const old = this._map.get(key);
            this._map.set(key, old === undefined ? String(value) : `${old}, ${value}`);
        }
        set(key, value) { this._map.set(String(key).toLowerCase(), String(value)); }
        get(key) { return this._map.get(String(key).toLowerCase()) ?? null; }
        has(key) { return this._map.has(String(key).toLowerCase()); }
        delete(key) { this._map.delete(String(key).toLowerCase()); }
        forEach(callback, self) { for (const [key, value] of this._map) callback.call(self, value, key, this); }
        keys() { return this._map.keys(); }
        values() { return this._map.values(); }
        entries() { return this._map.entries(); }
        [Symbol.iterator]() { return this._map.entries(); }
    }

    const encoder = {
        encode(text) {
            const bytes = [];
            for (const ch of String(text)) {
                let code = ch.codePointAt(0);
                if (code < 0x80) bytes.push(code);
                else if (code < 0x800) bytes.push(0xc0 | code >> 6, 0x80 | code & 63);
                else if (code < 0x10000) bytes.push(0xe0 | code >> 12, 0x80 | code >> 6 & 63, 0x80 | code & 63);
                else bytes.push(0xf0 | code >> 18, 0x80 | code >> 12 & 63, 0x80 | code >> 6 & 63, 0x80 | code & 63);
            }
            return new Uint8Array(bytes);
        },
        decode(input) {
            const bytes = input instanceof Uint8Array ? input : new Uint8Array(input?.buffer ?? input ?? []);
            let text = "";
            for (let index = 0; index < bytes.length;) {
                const byte = bytes[index++];
                if (byte < 0x80) text += String.fromCharCode(byte);
                else if (byte < 0xe0) text += String.fromCharCode((byte & 31) << 6 | bytes[index++] & 63);
                else if (byte < 0xf0) text += String.fromCharCode((byte & 15) << 12 | (bytes[index++] & 63) << 6 | bytes[index++] & 63);
                else text += String.fromCodePoint((byte & 7) << 18 | (bytes[index++] & 63) << 12 | (bytes[index++] & 63) << 6 | bytes[index++] & 63);
            }
            return text;
        },
    };
    class TextEncoder { get encoding() { return "utf-8"; } encode(text = "") { return encoder.encode(text); } }
    class TextDecoder { get encoding() { return "utf-8"; } decode(input) { return encoder.decode(input); } }

    class Blob {
        constructor(parts = [], options = {}) {
            this._text = parts.map((part) => part instanceof Blob ? part._text : typeof part === "string" ? part : encoder.decode(part)).join("");
            this.type = String(options.type ?? "");
        }
        get size() { return encoder.encode(this._text).length; }
        text() { return Promise.resolve(this._text); }
        arrayBuffer() { return Promise.resolve(encoder.encode(this._text).buffer); }
        slice(start, end) { return new Blob([this._text.slice(start, end)], { type: this.type }); }
    }
    class File extends Blob {
        constructor(parts, name, options) { super(parts, options); this.name = String(name); this.lastModified = Date.now(); }
    }
    class FormData {
        constructor(form, submitter = null) {
            this._list = [];
            if (form && form.localName === "form") {
                for (const [key, value] of collectForm(form, submitter)) this.append(key, value);
            }
        }
        append(key, value) { this._list.push([String(key), value instanceof Blob ? value : String(value)]); }
        set(key, value) { this.delete(key); this.append(key, value); }
        get(key) { return this._list.find(([name]) => name === String(key))?.[1] ?? null; }
        getAll(key) { return this._list.filter(([name]) => name === String(key)).map(([, value]) => value); }
        has(key) { return this._list.some(([name]) => name === String(key)); }
        delete(key) { this._list = this._list.filter(([name]) => name !== String(key)); }
        entries() { return this._list[Symbol.iterator](); }
        [Symbol.iterator]() { return this.entries(); }
    }
    function bodyText(body, headers) {
        if (body == null) return null;
        if (typeof body === "string") return body;
        if (body instanceof URLSearchParams) {
            if (headers && !headers.has("content-type")) headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
            return body.toString();
        }
        if (body instanceof FormData) {
            if (headers && !headers.has("content-type")) headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
            return new URLSearchParams(body._list.map(([key, value]) => [key, typeof value === "string" ? value : ""])).toString();
        }
        if (body instanceof Blob) return body._text;
        if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return encoder.decode(body);
        return String(body);
    }

    class Response {
        constructor(body = null, init = {}) {
            this._body = body == null ? "" : String(body);
            this.status = init.status ?? 200;
            this.statusText = init.statusText ?? "";
            this.headers = init.headers instanceof Headers ? init.headers : new Headers(init.headers);
            this.url = init.url ?? "";
            this.redirected = false;
            this.type = init.type ?? "basic";
            this.bodyUsed = false;
        }
        get ok() { return this.status >= 200 && this.status < 300; }
        _consume() {
            if (this.bodyUsed) return Promise.reject(new TypeError("Corpo já lido."));
            this.bodyUsed = true;
            return Promise.resolve(this._body);
        }
        text() { return this._consume(); }
        json() { return this._consume().then((text) => JSON.parse(text)); }
        arrayBuffer() { return this._consume().then((text) => encoder.encode(text).buffer); }
        blob() { return this._consume().then((text) => new Blob([text], { type: this.headers.get("content-type") ?? "" })); }
        formData() { return this._consume().then((text) => { const data = new FormData(); for (const [key, value] of new URLSearchParams(text)) data.append(key, value); return data; }); }
        clone() { return new Response(this._body, this); }
        static json(value, init) { return new Response(JSON.stringify(value), Object.assign({ headers: { "content-type": "application/json" } }, init)); }
        static error() { return new Response(null, { status: 0, type: "error" }); }
    }
    class Request {
        constructor(input, init = {}) {
            this.url = input instanceof Request ? input.url : resolveURL(String(input));
            this.method = String(init.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
            this.headers = new Headers(init.headers ?? (input instanceof Request ? input.headers : undefined));
            this._body = init.body ?? (input instanceof Request ? input._body : null);
            this.credentials = init.credentials ?? "same-origin";
            this.mode = init.mode ?? "cors";
            this.signal = init.signal ?? null;
        }
        clone() { return new Request(this); }
    }

    function fetch(input, init = {}) {
        return new Promise((resolve, reject) => {
            const requestObject = input instanceof Request && Object.keys(init).length === 0 ? input : new Request(input, init);
            if (requestObject.signal?.aborted) return reject(new DOMException("Abortado.", "AbortError"));
            const body = bodyText(requestObject._body, requestObject.headers);
            const sent = request({
                kind: "fetch",
                url: requestObject.url,
                method: requestObject.method,
                headers: Array.from(requestObject.headers),
                body,
            }, {
                done(response) {
                    if (response.error) return reject(new TypeError(`Falha de rede: ${response.error}`));
                    resolve(new Response(response.body, {
                        status: response.status,
                        statusText: response.statusText ?? "",
                        headers: response.headers,
                        url: response.url,
                        type: response.cors ? "cors" : "basic",
                    }));
                },
            });
            if (!sent) reject(new TypeError("Limite de requisições da página."));
            requestObject.signal?.addEventListener?.("abort", () => reject(new DOMException("Abortado.", "AbortError")));
        });
    }

    class XMLHttpRequestEventTarget extends EventTarget {}
    defineHandlers(XMLHttpRequestEventTarget.prototype);
    class XMLHttpRequest extends XMLHttpRequestEventTarget {
        constructor() {
            super();
            this.readyState = 0;
            this.status = 0;
            this.statusText = "";
            this.responseText = "";
            this.responseURL = "";
            this.responseType = "";
            this.timeout = 0;
            this.withCredentials = false;
            this.upload = new XMLHttpRequestEventTarget();
            this._headers = new Headers();
            this._responseHeaders = new Headers();
            this._aborted = false;
        }
        get response() {
            if (this.responseType === "json") { try { return JSON.parse(this.responseText); } catch (_) { return null; } }
            if (this.responseType === "arraybuffer") return encoder.encode(this.responseText).buffer;
            if (this.responseType === "blob") return new Blob([this.responseText]);
            if (this.responseType === "document") return null;
            return this.responseText;
        }
        get responseXML() { return null; }
        open(method, url, async = true) {
            if (async === false) throw new DOMException("XMLHttpRequest síncrono não é suportado.", "InvalidAccessError");
            this._method = String(method).toUpperCase();
            this._url = resolveURL(String(url));
            this._headers = new Headers();
            this._aborted = false;
            this._state(1);
        }
        setRequestHeader(key, value) { this._headers.append(key, value); }
        getResponseHeader(key) { return this._responseHeaders.get(key); }
        getAllResponseHeaders() { return Array.from(this._responseHeaders, ([key, value]) => `${key}: ${value}\r\n`).join(""); }
        overrideMimeType() {}
        _state(value) {
            this.readyState = value;
            this.dispatchEvent(new Event("readystatechange"));
        }
        send(body = null) {
            if (this.readyState !== 1) throw new DOMException("Estado inválido.", "InvalidStateError");
            const finish = (type) => {
                this.dispatchEvent(new ProgressEvent(type));
                this.dispatchEvent(new ProgressEvent("loadend"));
            };
            const sent = request({
                kind: "fetch",
                url: this._url,
                method: this._method,
                headers: Array.from(this._headers),
                body: bodyText(body, this._headers),
            }, {
                done: (response) => {
                    if (this._aborted) return;
                    if (response.error) {
                        this.status = 0;
                        this._state(4);
                        return finish("error");
                    }
                    this.status = response.status;
                    this.statusText = response.statusText ?? "";
                    this.responseURL = response.url;
                    this._responseHeaders = new Headers(response.headers);
                    this._state(2);
                    this.responseText = response.body ?? "";
                    this._state(3);
                    this._state(4);
                    finish("load");
                },
            });
            this.dispatchEvent(new ProgressEvent("loadstart"));
            if (!sent) setTimeout(() => { this._state(4); finish("error"); }, 0);
        }
        abort() {
            this._aborted = true;
            if (this.readyState > 0 && this.readyState < 4) {
                this._state(4);
                this.dispatchEvent(new ProgressEvent("abort"));
            }
            this.readyState = 0;
        }
    }
    XMLHttpRequest.UNSENT = 0; XMLHttpRequest.OPENED = 1; XMLHttpRequest.HEADERS_RECEIVED = 2;
    XMLHttpRequest.LOADING = 3; XMLHttpRequest.DONE = 4;

    // Scripts, images and stylesheets added by scripts.
    function startScript(element) {
        const handle = element[HANDLE];
        if (started.has(handle) || !element.isConnected) return;
        const type = (element.getAttribute("type") ?? "").trim().toLowerCase();
        if (!["", "text/javascript", "application/javascript", "text/ecmascript", "application/ecmascript", "application/x-javascript"].includes(type)) return;
        const src = element.getAttribute("src");
        if (src == null) {
            const source = element.textContent;
            if (!source.trim()) return;
            started.add(handle);
            runScript(element, source);
            return;
        }
        if (!src.trim()) return;
        started.add(handle);
        const fail = () => setTimeout(() => element.dispatchEvent(new Event("error")), 0);
        const sent = request({ kind: "script", url: resolveURL(src) }, {
            done(response) {
                if (response.error || response.body == null) return element.dispatchEvent(new Event("error"));
                runScript(element, response.body);
                element.dispatchEvent(new Event("load"));
            },
        });
        if (!sent) fail();
    }
    function runScript(element, source) {
        const previous = currentScript;
        currentScript = element;
        try {
            (0, eval)(source);
        } catch (error) {
            report(error);
        } finally {
            currentScript = previous;
        }
    }

    const imageState = new Map();
    const imageWaiters = new Map();
    const loadedKeys = new Set(config.images ?? []);
    function loadImage(element) {
        const handle = element[HANDLE];
        const key = native.imageKey(handle);
        const src = element.getAttribute("src") ?? "";
        if (key == null) {
            if (src.startsWith("data:")) {
                imageState.set(handle, "loaded");
                setTimeout(() => element.dispatchEvent(new Event("load")), 0);
            }
            return;
        }
        if (loadedKeys.has(key)) {
            if (imageState.get(handle) !== "loaded") {
                imageState.set(handle, "loaded");
                setTimeout(() => element.dispatchEvent(new Event("load")), 0);
            }
            return;
        }
        imageState.set(handle, "loading");
        let waiters = imageWaiters.get(key);
        if (waiters) { waiters.add(element); return; }
        waiters = new Set([element]);
        imageWaiters.set(key, waiters);
        const settle = (ok) => {
            imageWaiters.delete(key);
            if (ok) loadedKeys.add(key);
            for (const waiter of waiters) {
                imageState.set(waiter[HANDLE], ok ? "loaded" : "broken");
                waiter.dispatchEvent(new Event(ok ? "load" : "error"));
            }
        };
        const sent = request({ kind: "image", url: resolveURL(key), key }, { done: (response) => settle(!response.error) });
        if (!sent) setTimeout(() => settle(false), 0);
    }
    const loadedSheets = new Set(config.styles ?? []);
    function loadStylesheet(element) {
        const href = element.getAttribute("href");
        const rel = (element.getAttribute("rel") ?? "").toLowerCase().split(/\s+/);
        if (!href || !rel.includes("stylesheet")) return;
        if (loadedSheets.has(href)) return;
        loadedSheets.add(href);
        const sent = request({ kind: "css", url: resolveURL(href), key: href }, {
            done(response) { element.dispatchEvent(new Event(response.error ? "error" : "load")); },
        });
        if (!sent) loadedSheets.delete(href);
    }
    function Image(width, height) {
        const element = document.createElement("img");
        if (width !== undefined) element.width = width;
        if (height !== undefined) element.height = height;
        return element;
    }
    Image.prototype = global.HTMLImageElement.prototype;
    function Option(text = "", value, defaultSelected, selected) {
        const element = document.createElement("option");
        element.textContent = text;
        if (value !== undefined) element.value = value;
        if (defaultSelected || selected) element.selected = true;
        return element;
    }

    // --------------------------------------------------------- observers

    const intersectionObservers = new Set();
    class IntersectionObserver {
        constructor(callback, options = {}) {
            if (typeof callback !== "function") throw new TypeError("Callback inválido.");
            this._callback = callback;
            this.root = options.root ?? null;
            this.rootMargin = String(options.rootMargin ?? "0px");
            const thresholds = options.threshold ?? 0;
            this.thresholds = Array.isArray(thresholds) ? thresholds.map(Number) : [Number(thresholds)];
            this._targets = new Map();
            this._margin = this.rootMargin.split(/\s+/).map((value) => {
                const number = parseFloat(value) || 0;
                return value.endsWith("%") ? number / 100 * viewportHeight : number;
            });
        }
        observe(target) {
            if (!(target instanceof Element)) throw new TypeError("Alvo inválido.");
            if (!this._targets.has(target)) this._targets.set(target, null);
            intersectionObservers.add(this);
            observationRequested = true;
        }
        unobserve(target) { this._targets.delete(target); }
        disconnect() { this._targets.clear(); intersectionObservers.delete(this); }
        takeRecords() { return []; }
        _check() {
            const [top = 0, right = top, bottom = top, left = right] = this._margin;
            const root = { top: -top, left: -left, bottom: viewportHeight + bottom, right: viewportWidth + right };
            const entries = [];
            for (const [target, previous] of this._targets) {
                const rect = target.getBoundingClientRect();
                const visibleWidth = Math.min(rect.right, root.right) - Math.max(rect.left, root.left);
                const visibleHeight = Math.min(rect.bottom, root.bottom) - Math.max(rect.top, root.top);
                const area = rect.width * rect.height;
                const intersecting = target.isConnected && visibleWidth >= 0 && visibleHeight >= 0 && (rect.width > 0 || rect.height > 0);
                const ratio = intersecting && area > 0 ? Math.max(0, visibleWidth) * Math.max(0, visibleHeight) / area : intersecting ? 1 : 0;
                const level = this.thresholds.filter((threshold) => ratio >= threshold && (threshold > 0 || intersecting)).length;
                if (previous !== null && previous === level) continue;
                this._targets.set(target, level);
                entries.push({
                    target,
                    isIntersecting: intersecting && level > 0,
                    intersectionRatio: ratio,
                    boundingClientRect: rect,
                    intersectionRect: intersecting ? new DOMRect(Math.max(rect.left, root.left), Math.max(rect.top, root.top), Math.max(0, visibleWidth), Math.max(0, visibleHeight)) : new DOMRect(),
                    rootBounds: new DOMRect(0, 0, viewportWidth, viewportHeight),
                    time: performance.now(),
                    isVisible: intersecting,
                });
            }
            if (entries.length) guard(this._callback, this, [entries, this]);
        }
    }
    const resizeObservers = new Set();
    class ResizeObserver {
        constructor(callback) { this._callback = callback; this._targets = new Map(); }
        observe(target) { this._targets.set(target, null); resizeObservers.add(this); observationRequested = true; }
        unobserve(target) { this._targets.delete(target); }
        disconnect() { this._targets.clear(); resizeObservers.delete(this); }
        _check() {
            const entries = [];
            for (const [target, previous] of this._targets) {
                const rect = target.getBoundingClientRect();
                const key = rect.width + "x" + rect.height;
                if (key === previous) continue;
                this._targets.set(target, key);
                const size = { inlineSize: rect.width, blockSize: rect.height };
                entries.push({ target, contentRect: new DOMRect(0, 0, rect.width, rect.height), borderBoxSize: [size], contentBoxSize: [size] });
            }
            if (entries.length) guard(this._callback, this, [entries, this]);
        }
    }
    let observationRequested = false;
    function observe() {
        observationRequested = false;
        for (const observer of Array.from(intersectionObservers)) observer._check();
        for (const observer of Array.from(resizeObservers)) observer._check();
    }
    class PerformanceObserver {
        observe() {}
        disconnect() {}
        takeRecords() { return []; }
    }
    PerformanceObserver.supportedEntryTypes = [];

    // ---------------------------------------------------------- window

    const startTime = Date.now();
    const performance = {
        now: () => native.now(),
        timeOrigin: startTime,
        timing: { navigationStart: startTime, domContentLoadedEventEnd: startTime, loadEventEnd: startTime, responseStart: startTime, fetchStart: startTime },
        navigation: { type: 0, redirectCount: 0 },
        mark() {}, measure() {}, clearMarks() {}, clearMeasures() {},
        getEntries: () => [], getEntriesByType: () => [], getEntriesByName: () => [],
        toJSON() { return {}; },
    };

    function matchMedia(text) {
        const query = String(text);
        const test = (part) => {
            part = part.trim().toLowerCase();
            let match;
            if ((match = /\(\s*min-width\s*:\s*([\d.]+)(px|em|rem)?\s*\)/.exec(part))) return viewportWidth >= parseFloat(match[1]) * (match[2] && match[2] !== "px" ? 16 : 1);
            if ((match = /\(\s*max-width\s*:\s*([\d.]+)(px|em|rem)?\s*\)/.exec(part))) return viewportWidth <= parseFloat(match[1]) * (match[2] && match[2] !== "px" ? 16 : 1);
            if ((match = /\(\s*min-height\s*:\s*([\d.]+)px\s*\)/.exec(part))) return viewportHeight >= parseFloat(match[1]);
            if ((match = /\(\s*max-height\s*:\s*([\d.]+)px\s*\)/.exec(part))) return viewportHeight <= parseFloat(match[1]);
            if (/orientation\s*:\s*landscape/.test(part)) return viewportWidth >= viewportHeight;
            if (/orientation\s*:\s*portrait/.test(part)) return viewportWidth < viewportHeight;
            if (/prefers-color-scheme\s*:\s*light/.test(part)) return true;
            if (/prefers-|hover\s*:\s*none|pointer\s*:\s*coarse|print/.test(part)) return false;
            if (/hover\s*:\s*hover|pointer\s*:\s*fine/.test(part)) return true;
            return /^(all|screen|only screen)?$/.test(part.replace(/\band\b/g, "").trim()) || part.includes("screen");
        };
        const matches = query.split(",").some((part) => part.split(/\band\b/).every((piece) => test(piece) || !piece.trim()));
        const result = Object.assign(new EventTarget(), {
            matches,
            media: query,
            onchange: null,
            addListener() {},
            removeListener() {},
        });
        return result;
    }

    function getComputedStyle(element) {
        const inline = element instanceof Element ? parseDeclarations(element.getAttribute("style")) : new Map();
        const rect = element instanceof Element ? native.rect(element[HANDLE]) : null;
        const defaults = {
            display: rect ? (["span", "a", "b", "i", "em", "strong", "img", "small", "label"].includes(element.localName) ? "inline" : "block") : "none",
            visibility: "visible", opacity: "1", position: "static", float: "none", overflow: "visible",
            width: rect ? rect[2] + "px" : "auto", height: rect ? rect[3] + "px" : "auto",
            "margin-top": "0px", "margin-right": "0px", "margin-bottom": "0px", "margin-left": "0px",
            "padding-top": "0px", "padding-right": "0px", "padding-bottom": "0px", "padding-left": "0px",
            "border-top-width": "0px", "border-right-width": "0px", "border-bottom-width": "0px", "border-left-width": "0px",
            "box-sizing": "content-box", transform: "none", "font-size": "16px", "line-height": "normal",
            "z-index": "auto", "pointer-events": "auto", "transition-duration": "0s", "animation-duration": "0s",
            "background-image": "none", color: "rgb(28, 33, 39)", "font-family": "sans-serif",
        };
        const value = (name) => {
            name = String(name).toLowerCase();
            if (inline.has(name) && !(name === "width" || name === "height")) return inline.get(name).replace(/\s*!important$/, "");
            return defaults[name] ?? "";
        };
        const api = { getPropertyValue: value, getPropertyPriority: () => "" };
        return new Proxy(api, {
            get(target, key) {
                if (typeof key === "symbol") return undefined;
                if (key in target) return target[key];
                if (key === "length") return Object.keys(defaults).length;
                return value(camelToKebab(key));
            },
        });
    }

    const navigator = {
        userAgent: config.userAgent,
        appVersion: config.userAgent.replace(/^Mozilla\//, ""),
        appName: "Netscape",
        appCodeName: "Mozilla",
        product: "Gecko",
        vendor: "",
        platform: "Linux x86_64",
        language: "pt-BR",
        languages: ["pt-BR", "pt", "en"],
        cookieEnabled: true,
        onLine: true,
        doNotTrack: "1",
        globalPrivacyControl: true,
        hardwareConcurrency: 4,
        deviceMemory: 4,
        maxTouchPoints: 0,
        webdriver: false,
        pdfViewerEnabled: false,
        plugins: [],
        mimeTypes: [],
        javaEnabled: () => false,
        // Beacons only report; the shield's rules already stop most of them.
        sendBeacon: () => false,
        vibrate: () => false,
        clipboard: { writeText: () => Promise.reject(new DOMException("Indisponível.", "NotAllowedError")), readText: () => Promise.reject(new DOMException("Indisponível.", "NotAllowedError")) },
        permissions: { query: () => Promise.resolve({ state: "denied", onchange: null, addEventListener() {} }) },
        storage: { estimate: () => Promise.resolve({ usage: 0, quota: STORAGE_QUOTA }), persist: () => Promise.resolve(false), persisted: () => Promise.resolve(false) },
        connection: { effectiveType: "4g", downlink: 10, rtt: 50, saveData: false, addEventListener() {}, removeEventListener() {} },
    };
    // Intl for engines without it: Portuguese and English, the languages
    // the browser reports, with English for anything else.
    const IntlShim = (() => {
        const words = {
            pt: {
                months: ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"],
                short: ["jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez."],
                days: ["domingo", "segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado"],
                shortDays: ["dom.", "seg.", "ter.", "qua.", "qui.", "sex.", "sáb."],
                group: ".", decimal: ",", list: " e ", listOr: " ou ",
                units: { second: ["segundo", "segundos"], minute: ["minuto", "minutos"], hour: ["hora", "horas"], day: ["dia", "dias"], week: ["semana", "semanas"], month: ["mês", "meses"], quarter: ["trimestre", "trimestres"], year: ["ano", "anos"] },
                future: (text) => `em ${text}`, past: (text) => `há ${text}`,
                compact: [[1e12, " tri"], [1e9, " bi"], [1e6, " mi"], [1e3, " mil"]],
            },
            en: {
                months: ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
                short: ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
                days: ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"],
                shortDays: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
                group: ",", decimal: ".", list: ", and ", listOr: ", or ",
                units: { second: ["second", "seconds"], minute: ["minute", "minutes"], hour: ["hour", "hours"], day: ["day", "days"], week: ["week", "weeks"], month: ["month", "months"], quarter: ["quarter", "quarters"], year: ["year", "years"] },
                future: (text) => `in ${text}`, past: (text) => `${text} ago`,
                compact: [[1e12, "T"], [1e9, "B"], [1e6, "M"], [1e3, "K"]],
            },
        };
        const symbols = { USD: "$", BRL: "R$", EUR: "€", GBP: "£", JPY: "¥", CNY: "CN¥", ARS: "$", MXN: "$", CAD: "CA$", AUD: "A$" };
        function pick(locales) {
            const list = locales == null ? [] : Array.isArray(locales) ? locales : [locales];
            const requested = String(list.find((item) => typeof item === "string" || item instanceof Locale) ?? navigator.language);
            return requested.toLowerCase().startsWith("pt") ? (/^pt-pt/i.test(requested) ? "pt-PT" : "pt-BR")
                : requested.toLowerCase().startsWith("en") ? (/^en-gb/i.test(requested) ? "en-GB" : "en-US") : "en-US";
        }
        const language = (locale) => locale.slice(0, 2);
        const pad = (value, size = 2) => String(value).padStart(size, "0");

        function group(integer, separator) {
            return integer.replace(/\B(?=(\d{3})+(?!\d))/g, separator);
        }
        class NumberFormat {
            constructor(locales, options = {}) {
                this._locale = pick(locales);
                const style = options.style ?? "decimal";
                const currencyDigits = style === "currency" ? (options.currency === "JPY" ? 0 : 2) : 0;
                const minimum = options.minimumFractionDigits ?? currencyDigits;
                const maximum = Math.max(minimum, options.maximumFractionDigits ?? (style === "currency" ? currencyDigits : style === "percent" ? 0 : 3));
                this._options = { ...options, style, minimumFractionDigits: minimum, maximumFractionDigits: maximum, useGrouping: options.useGrouping ?? true };
            }
            resolvedOptions() { return { locale: this._locale, numberingSystem: "latn", ...this._options }; }
            formatToParts(value) { return [{ type: "literal", value: this.format(value) }]; }
            format(value) {
                const options = this._options;
                const words_ = words[language(this._locale)];
                let number = Number(value);
                if (Number.isNaN(number)) return "NaN";
                if (!Number.isFinite(number)) return (number < 0 ? "-" : "") + "∞";
                if (options.style === "percent") number *= 100;
                let suffix = "";
                if (options.notation === "compact") {
                    for (const [size, label] of words_.compact) {
                        if (Math.abs(number) >= size) {
                            number /= size;
                            suffix = label;
                            break;
                        }
                    }
                }
                const maximum = options.notation === "compact" && options.maximumFractionDigits === 3 ? (Math.abs(number) < 10 ? 1 : 0) : options.maximumFractionDigits;
                let [integer, fraction = ""] = Math.abs(number).toFixed(Math.min(20, maximum)).split(".");
                fraction = fraction.replace(/0+$/, "").padEnd(Math.min(options.minimumFractionDigits, maximum), "0");
                if (options.minimumIntegerDigits) integer = integer.padStart(options.minimumIntegerDigits, "0");
                const grouped = options.useGrouping === false ? integer : group(integer, words_.group);
                let text = grouped + (fraction ? words_.decimal + fraction : "") + suffix;
                if (options.style === "percent") text += language(this._locale) === "pt" ? "%" : "%";
                if (options.style === "currency") {
                    const symbol = options.currencyDisplay === "code" ? options.currency + " " : symbols[options.currency] ?? options.currency + " ";
                    text = language(this._locale) === "pt" ? `${symbol} ${text}` : symbol + text;
                }
                if (options.style === "unit" && options.unit) text += " " + options.unit;
                const negative = number < 0 && Number(text.replace(/[^\d]/g, "")) !== 0;
                return (negative ? "-" : options.signDisplay === "always" || (options.signDisplay === "exceptZero" && number > 0) ? "+" : "") + text;
            }
            static supportedLocalesOf(locales) { return [].concat(locales ?? []).map(String); }
        }

        function fields(date, utc) {
            const get = (name) => date[(utc ? "getUTC" : "get") + name]();
            return { year: get("FullYear"), month: get("Month"), day: get("Date"), weekday: get("Day"), hour: get("Hours"), minute: get("Minutes"), second: get("Seconds") };
        }
        class DateTimeFormat {
            constructor(locales, options = {}) {
                this._locale = pick(locales);
                const o = { ...options };
                const styles = { full: { weekday: "long", year: "numeric", month: "long", day: "numeric" }, long: { year: "numeric", month: "long", day: "numeric" }, medium: { year: "numeric", month: "short", day: "numeric" }, short: { year: "numeric", month: "2-digit", day: "2-digit" } };
                if (o.dateStyle) Object.assign(o, styles[o.dateStyle] ?? {});
                if (o.timeStyle) Object.assign(o, { hour: "2-digit", minute: "2-digit" }, o.timeStyle === "short" ? {} : { second: "2-digit" });
                const any = ["weekday", "year", "month", "day", "hour", "minute", "second"].some((key) => o[key] !== undefined);
                if (!any) Object.assign(o, { year: "numeric", month: "numeric", day: "numeric" });
                this._options = o;
            }
            resolvedOptions() { return { locale: this._locale, calendar: "gregory", numberingSystem: "latn", timeZone: this._options.timeZone ?? "UTC", ...this._options }; }
            formatToParts(value) {
                const o = this._options;
                const date = value === undefined ? new Date() : new Date(value);
                if (Number.isNaN(date.getTime())) throw new RangeError("Data inválida.");
                const f = fields(date, String(o.timeZone ?? "").toUpperCase() === "UTC");
                const pt = language(this._locale) === "pt";
                const w = words[pt ? "pt" : "en"];
                const parts = [];
                const add = (type, text) => parts.push({ type, value: String(text) });
                const literal = (text) => parts.push({ type: "literal", value: text });
                const monthText = o.month === "long" ? w.months[f.month] : o.month === "short" ? w.short[f.month] : o.month === "narrow" ? w.months[f.month][0].toUpperCase() : o.month === "2-digit" ? pad(f.month + 1) : f.month + 1;
                const dayText = o.day === "2-digit" ? pad(f.day) : f.day;
                const yearText = o.year === "2-digit" ? pad(f.year % 100) : f.year;
                const textual = o.month === "long" || o.month === "short";
                if (o.weekday) {
                    add("weekday", o.weekday === "long" ? w.days[f.weekday] : w.shortDays[f.weekday]);
                    if (o.day || o.month || o.year) literal(", ");
                }
                if (textual) {
                    if (pt) {
                        if (o.day) { add("day", dayText); literal(" de "); }
                        add("month", monthText);
                        if (o.year) { literal(" de "); add("year", yearText); }
                    } else {
                        add("month", monthText);
                        if (o.day) { literal(" "); add("day", dayText); }
                        if (o.year) { literal(o.day ? ", " : " "); add("year", yearText); }
                    }
                } else {
                    const order = pt || this._locale === "en-GB" ? ["day", "month", "year"] : ["month", "day", "year"];
                    const values = { day: dayText, month: monthText, year: yearText };
                    const present = order.filter((key) => o[key] !== undefined);
                    present.forEach((key, index) => { if (index) literal("/"); add(key, values[key]); });
                }
                if (o.hour !== undefined || o.minute !== undefined) {
                    if (parts.length) literal(pt ? ", " : ", ");
                    const twelve = o.hour12 ?? (o.hourCycle ? o.hourCycle.startsWith("h1") : !pt && this._locale === "en-US");
                    const hour = twelve ? (f.hour % 12 || 12) : f.hour;
                    if (o.hour !== undefined) add("hour", o.hour === "2-digit" || (!twelve && o.minute !== undefined) ? pad(hour) : hour);
                    if (o.minute !== undefined) { if (o.hour !== undefined) literal(":"); add("minute", pad(f.minute)); }
                    if (o.second !== undefined) { literal(":"); add("second", pad(f.second)); }
                    if (twelve) { literal(" "); add("dayPeriod", f.hour < 12 ? "AM" : "PM"); }
                }
                return parts;
            }
            format(value) { return this.formatToParts(value).map((part) => part.value).join(""); }
            formatRange(start, end) { return `${this.format(start)} – ${this.format(end)}`; }
            static supportedLocalesOf(locales) { return [].concat(locales ?? []).map(String); }
        }
        class PluralRules {
            constructor(locales, options = {}) { this._locale = pick(locales); this._type = options.type ?? "cardinal"; }
            resolvedOptions() { return { locale: this._locale, type: this._type, pluralCategories: ["one", "other"] }; }
            select(value) {
                const number = Math.abs(Number(value));
                if (this._type === "ordinal") {
                    if (language(this._locale) === "pt") return "other";
                    const ten = number % 10, hundred = number % 100;
                    return ten === 1 && hundred !== 11 ? "one" : ten === 2 && hundred !== 12 ? "two" : ten === 3 && hundred !== 13 ? "few" : "other";
                }
                if (language(this._locale) === "pt") return Math.floor(number) <= 1 && this._locale !== "pt-PT" ? "one" : number === 1 ? "one" : "other";
                return number === 1 ? "one" : "other";
            }
            static supportedLocalesOf(locales) { return [].concat(locales ?? []).map(String); }
        }
        const fold = (text, sensitivity) => {
            let value = String(text);
            if (sensitivity === "base" || sensitivity === "accent") value = value.toLowerCase();
            if (sensitivity === "base") value = value.normalize("NFD").replace(/[̀-ͯ]/g, "");
            return value;
        };
        class Collator {
            constructor(locales, options = {}) {
                this._locale = pick(locales);
                this._options = options;
                this.compare = (a, b) => {
                    let left = fold(a, options.sensitivity), right = fold(b, options.sensitivity);
                    if (options.numeric) {
                        const split = (text) => text.split(/(\d+)/).map((part, index) => index % 2 ? Number(part) : part);
                        const x = split(left), y = split(right);
                        for (let index = 0; index < Math.min(x.length, y.length); index++) {
                            if (x[index] !== y[index]) return x[index] < y[index] ? -1 : 1;
                        }
                        return x.length - y.length;
                    }
                    left = left.normalize("NFD"); right = right.normalize("NFD");
                    const plainLeft = left.toLowerCase(), plainRight = right.toLowerCase();
                    if (plainLeft !== plainRight) return plainLeft < plainRight ? -1 : 1;
                    return left === right ? 0 : left < right ? 1 : -1;
                };
            }
            resolvedOptions() { return { locale: this._locale, usage: "sort", sensitivity: "variant", ...this._options }; }
            static supportedLocalesOf(locales) { return [].concat(locales ?? []).map(String); }
        }
        class RelativeTimeFormat {
            constructor(locales, options = {}) { this._locale = pick(locales); this._options = options; }
            format(value, unit) {
                const w = words[language(this._locale)];
                const name = String(unit).replace(/s$/, "");
                const forms = w.units[name];
                if (!forms) throw new RangeError("Unidade inválida.");
                const number = Number(value);
                if (this._options.numeric === "auto" && name === "day" && Math.abs(number) <= 1) {
                    const pt = language(this._locale) === "pt";
                    return number === 0 ? (pt ? "hoje" : "today") : number > 0 ? (pt ? "amanhã" : "tomorrow") : (pt ? "ontem" : "yesterday");
                }
                const amount = Math.abs(number);
                const text = `${new NumberFormat(this._locale).format(amount)} ${amount === 1 ? forms[0] : forms[1]}`;
                return number < 0 || Object.is(number, -0) ? w.past(text) : w.future(text);
            }
            formatToParts(value, unit) { return [{ type: "literal", value: this.format(value, unit) }]; }
            resolvedOptions() { return { locale: this._locale, style: "long", numeric: "always", ...this._options }; }
        }
        class ListFormat {
            constructor(locales, options = {}) { this._locale = pick(locales); this._options = options; }
            format(list) {
                const items = Array.from(list, String);
                const w = words[language(this._locale)];
                const last = this._options.type === "disjunction" ? w.listOr : w.list;
                if (items.length <= 1) return items.join("");
                if (items.length === 2) return items[0] + last.replace(/^, /, " ") + items[1];
                return items.slice(0, -1).join(", ") + last + items[items.length - 1];
            }
        }
        class Locale {
            constructor(tag) {
                const [languageCode, ...rest] = String(tag).split(/[-_]/);
                this.language = languageCode.toLowerCase();
                this.region = rest.find((part) => /^[A-Za-z]{2}$|^\d{3}$/.test(part))?.toUpperCase();
                this.baseName = this.region ? `${this.language}-${this.region}` : this.language;
            }
            maximize() { return this; }
            minimize() { return this; }
            toString() { return this.baseName; }
        }
        class DisplayNames {
            constructor(locales, options = {}) { this._options = options; }
            of(code) { return String(code); }
        }
        class Segmenter {
            constructor(locales, options = {}) { this._granularity = options.granularity ?? "grapheme"; }
            segment(text) {
                const value = String(text);
                const pieces = this._granularity === "word" ? value.split(/(\s+)/).filter(Boolean) : this._granularity === "sentence" ? value.split(/(?<=[.!?])\s+/) : Array.from(value);
                let index = 0;
                return pieces.map((segment) => { const item = { segment, index, input: value, isWordLike: /\w/.test(segment) }; index += segment.length; return item; });
            }
        }
        // These three may be called without `new`, like the built-ins.
        const callable = (Class) => {
            const constructor = function (...args) { return new Class(...args); };
            Object.defineProperty(constructor, "name", { value: Class.name });
            constructor.prototype = Class.prototype;
            Object.defineProperty(Class.prototype, "constructor", { value: constructor, configurable: true, writable: true });
            constructor.supportedLocalesOf = Class.supportedLocalesOf;
            return constructor;
        };
        return {
            NumberFormat: callable(NumberFormat), DateTimeFormat: callable(DateTimeFormat), Collator: callable(Collator),
            PluralRules, RelativeTimeFormat, ListFormat, Locale, DisplayNames, Segmenter,
            getCanonicalLocales: (locales) => [].concat(locales ?? []).map((tag) => new Locale(tag).baseName),
            supportedValuesOf: () => [],
        };
    })();
    if (typeof global.Intl === "undefined") {
        global.Intl = IntlShim;
        const define = (prototype, name, value) => Object.defineProperty(prototype, name, { value, writable: true, configurable: true });
        define(Number.prototype, "toLocaleString", function (locales, options) { return new IntlShim.NumberFormat(locales, options).format(this); });
        define(Date.prototype, "toLocaleString", function (locales, options) {
            return new IntlShim.DateTimeFormat(locales, options ?? { year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit" }).format(this);
        });
        define(Date.prototype, "toLocaleDateString", function (locales, options) { return new IntlShim.DateTimeFormat(locales, options).format(this); });
        define(Date.prototype, "toLocaleTimeString", function (locales, options) {
            return new IntlShim.DateTimeFormat(locales, options ?? { hour: "numeric", minute: "2-digit", second: "2-digit" }).format(this);
        });
        define(String.prototype, "localeCompare", function (other, locales, options) { return new IntlShim.Collator(locales, options).compare(this, other); });
    }

    const screen = {
        width: 1920, height: 1080, availWidth: 1920, availHeight: 1080, colorDepth: 24, pixelDepth: 24,
        orientation: { type: "landscape-primary", angle: 0, addEventListener() {}, removeEventListener() {} },
    };
    // Random bytes and digests come from Rust: operating system entropy
    // and the SHA family, since pages build login nonces with them.
    function bytesOf(data) {
        if (data instanceof ArrayBuffer) return new Uint8Array(data);
        if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
        throw new TypeError("Dados devem ser ArrayBuffer ou uma view.");
    }
    function toHex(bytes) {
        let hex = "";
        for (const byte of bytes) hex += (byte < 16 ? "0" : "") + byte.toString(16);
        return hex;
    }
    function fromHex(hex) {
        const bytes = new Uint8Array(hex.length / 2);
        for (let index = 0; index < bytes.length; index++) bytes[index] = parseInt(hex.substr(index * 2, 2), 16);
        return bytes;
    }
    const crypto = {
        getRandomValues(array) {
            if (!ArrayBuffer.isView(array) || array instanceof Float32Array || array instanceof Float64Array || array instanceof DataView) {
                throw new DOMException("Tipo de array não aceito.", "TypeMismatchError");
            }
            if (array.byteLength > 65536) throw new DOMException("Mais de 65536 bytes pedidos.", "QuotaExceededError");
            new Uint8Array(array.buffer, array.byteOffset, array.byteLength).set(fromHex(native.random(array.byteLength)));
            return array;
        },
        randomUUID() {
            const bytes = fromHex(native.random(16));
            bytes[6] = (bytes[6] & 0x0f) | 0x40;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            const hex = toHex(bytes);
            return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
        },
        subtle: {
            digest(algorithm, data) {
                const name = typeof algorithm === "string" ? algorithm : algorithm?.name;
                try {
                    const hex = native.digest(String(name), toHex(bytesOf(data)));
                    if (hex == null) return NativePromise.reject(new DOMException("Algoritmo não suportado.", "NotSupportedError"));
                    return NativePromise.resolve(fromHex(hex).buffer);
                } catch (error) {
                    return NativePromise.reject(error);
                }
            },
        },
    };
    function btoa(value) {
        const output = native.btoa(String(value));
        if (output == null) throw new DOMException("Caractere fora de Latin1.", "InvalidCharacterError");
        return output;
    }
    function atob(value) {
        const output = native.atob(String(value));
        if (output == null) throw new DOMException("Base64 inválido.", "InvalidCharacterError");
        return output;
    }

    const consoleMethods = {};
    for (const name of ["log", "info", "debug", "trace", "dir", "dirxml", "table", "group", "groupCollapsed", "groupEnd", "time", "timeEnd", "timeLog", "count", "countReset", "assert", "clear", "profile", "profileEnd"]) {
        consoleMethods[name] = () => {};
    }
    consoleMethods.warn = () => {};
    consoleMethods.error = (...parts) => native.effect("error", parts.map((part) => part instanceof Error ? (part.stack ? `${part}\n${part.stack}` : `${part}`) : typeof part === "string" ? part : (() => { try { return JSON.stringify(part); } catch (_) { return String(part); } })()).join(" ").slice(0, 2000));

    class AbortSignal extends EventTarget {
        constructor() { super(); this.aborted = false; this.reason = undefined; }
        throwIfAborted() { if (this.aborted) throw this.reason; }
        static abort(reason) { const signal = new AbortSignal(); signal.aborted = true; signal.reason = reason ?? new DOMException("Abortado.", "AbortError"); return signal; }
        static timeout(ms) { const controller = new AbortController(); setTimeout(() => controller.abort(new DOMException("Tempo esgotado.", "TimeoutError")), ms); return controller.signal; }
        static any(signals) { const controller = new AbortController(); for (const signal of signals) signal.addEventListener("abort", () => controller.abort(signal.reason)); return controller.signal; }
    }
    defineHandlers(AbortSignal.prototype);
    class AbortController {
        constructor() { this.signal = new AbortSignal(); }
        abort(reason) {
            if (this.signal.aborted) return;
            this.signal.aborted = true;
            this.signal.reason = reason ?? new DOMException("Abortado.", "AbortError");
            this.signal.dispatchEvent(new Event("abort"));
        }
    }
    class MessageChannel {
        constructor() {
            const make = () => Object.assign(new EventTarget(), { onmessage: null, start() {}, close() {} });
            this.port1 = make();
            this.port2 = make();
            const link = (from, to) => {
                from.postMessage = (data) => setTimeout(() => deliver(to, new MessageEvent("message", { data: cloneValue(data) })), 0);
            };
            link(this.port1, this.port2);
            link(this.port2, this.port1);
        }
    }
    class BroadcastChannel extends EventTarget {
        constructor(name) { super(); this.name = name; }
        postMessage() {}
        close() {}
    }
    // The structured clone algorithm, for postMessage and structuredClone.
    function cloneValue(value, seen = new Map()) {
        if (typeof value === "function" || typeof value === "symbol") throw new DOMException("Valor não clonável.", "DataCloneError");
        if (value === null || typeof value !== "object") return value;
        if (seen.has(value)) return seen.get(value);
        if (value instanceof Node || value instanceof EventTarget || value === global) throw new DOMException("Valor não clonável.", "DataCloneError");
        let copy;
        if (value instanceof Date) copy = new Date(value.getTime());
        else if (value instanceof RegExp) copy = new RegExp(value.source, value.flags);
        else if (value instanceof ArrayBuffer) copy = value.slice(0);
        else if (value instanceof DataView) copy = new DataView(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
        else if (ArrayBuffer.isView(value)) copy = new value.constructor(value);
        else if (value instanceof Blob || value instanceof ImageData) copy = value;
        else if (value instanceof Boolean || value instanceof Number || value instanceof String) copy = Object(value.valueOf());
        else if (value instanceof Error) {
            copy = new ({ EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError }[value.name] ?? Error)(value.message);
        }
        if (copy !== undefined) {
            seen.set(value, copy);
            return copy;
        }
        if (value instanceof Map) {
            copy = new Map();
            seen.set(value, copy);
            for (const [key, item] of value) copy.set(cloneValue(key, seen), cloneValue(item, seen));
            return copy;
        }
        if (value instanceof Set) {
            copy = new Set();
            seen.set(value, copy);
            for (const item of value) copy.add(cloneValue(item, seen));
            return copy;
        }
        copy = Array.isArray(value) ? new Array(value.length) : {};
        seen.set(value, copy);
        for (const key of Object.keys(value)) copy[key] = cloneValue(value[key], seen);
        return copy;
    }

    // Workers share the page's thread: each runs in a function scope whose
    // parameters shadow `self`, `window`, `document` and the messaging
    // globals, so the code sees a worker environment. Messages are cloned
    // and delivered as tasks; terminate() stops them and the worker's timers.
    const blobURLs = new Map();
    function dataURLText(url) {
        const comma = url.indexOf(",");
        if (comma < 0) return null;
        const meta = url.slice(5, comma), body = url.slice(comma + 1);
        try {
            if (/;base64$/i.test(meta)) return encoder.decode(Uint8Array.from(atob(body), (ch) => ch.charCodeAt(0)));
            return decodeURIComponent(body);
        } catch (_) {
            return null;
        }
    }
    function scriptText(url) {
        if (url.startsWith("blob:")) return blobURLs.get(url)?._text ?? null;
        if (/^data:/i.test(url)) return dataURLText(url);
        return undefined;
    }
    const SHADOWED = ["window", "document", "parent", "top", "frames", "opener", "localStorage", "sessionStorage", "requestAnimationFrame", "cancelAnimationFrame", "alert", "confirm", "prompt"];
    class WorkerScope extends EventTarget {
        constructor(worker, href, name) {
            super();
            this._worker = worker;
            this._closed = false;
            this._timers = new Set();
            this._handlers = () => [null, null];
            this.onmessage = null;
            this.onerror = null;
            this.name = String(name ?? "");
            const parts = new URL(href.startsWith("blob:") || /^data:/i.test(href) ? location.href : href);
            this.location = Object.freeze({ href, origin: location.origin, protocol: parts.protocol, host: parts.host, hostname: parts.hostname, port: parts.port, pathname: parts.pathname, search: parts.search, hash: parts.hash, toString: () => href });
            this.navigator = navigator;
        }
        postMessage(data) {
            if (this._closed) return;
            const copy = cloneValue(data);
            this._later(() => this._worker._receive(copy));
        }
        close() {
            this._closed = true;
            for (const [id, interval] of this._timers) (interval ? clearInterval : clearTimeout)(id);
            this._timers.clear();
        }
        importScripts(...urls) {
            for (const url of urls) {
                const text = scriptText(resolveURL(String(url)));
                if (typeof text !== "string") throw new DOMException("importScripts só aceita blob: e data: nesta versão.", "NetworkError");
                this._evaluate(text);
            }
        }
        _later(callback) { if (!this._closed) setTimeout(() => { if (!this._closed) callback(); }, 0); }
        _globals() {
            const scope = this;
            // Timers the worker sets are tracked so terminate() can stop them.
            const timer = (interval) => (callback, delay, ...args) => {
                if (scope._closed || scope._timers.size >= 4096) return 0;
                const entry = [0, interval];
                entry[0] = (interval ? setInterval : setTimeout)((...values) => {
                    if (!interval) scope._timers.delete(entry);
                    if (!scope._closed && typeof callback === "function") Reflect.apply(callback, scope, values);
                }, delay, ...args);
                scope._timers.add(entry);
                return entry[0];
            };
            const values = {
                self: scope, globalThis: scope, postMessage: scope.postMessage.bind(scope), close: scope.close.bind(scope),
                importScripts: scope.importScripts.bind(scope), addEventListener: scope.addEventListener.bind(scope),
                removeEventListener: scope.removeEventListener.bind(scope), dispatchEvent: scope.dispatchEvent.bind(scope),
                setTimeout: timer(false), setInterval: timer(true), location: scope.location, name: scope.name,
                onmessage: null, onerror: null,
            };
            for (const name of SHADOWED) values[name] = undefined;
            return values;
        }
        _evaluate(source) {
            const globals = this._globals();
            const names = Object.keys(globals);
            const run = new Function(...names, `${source}\n;return function () { return [typeof onmessage === "function" ? onmessage : null, typeof onerror === "function" ? onerror : null]; };`);
            const handlers = Reflect.apply(run, this, names.map((name) => globals[name]));
            const previous = this._handlers;
            this._handlers = () => {
                const [message, error] = handlers();
                const [oldMessage, oldError] = previous();
                return [message ?? oldMessage, error ?? oldError];
            };
        }
        _run(source) {
            try {
                this._evaluate(source);
            } catch (error) {
                report(error);
                this._worker._error(error);
            }
        }
        _receive(data) {
            if (this._closed) return;
            const event = new MessageEvent("message", { data });
            // `self.onmessage` runs during dispatch; a bare `onmessage = ...`
            // in the worker code is a local the scope reads back.
            this.dispatchEvent(event);
            const handler = typeof this.onmessage === "function" ? null : this._handlers()[0];
            if (handler) {
                try {
                    Reflect.apply(handler, this, [event]);
                } catch (error) {
                    report(error);
                    this._worker._error(error);
                }
            }
        }
    }
    let workerCount = 0;
    class Worker extends EventTarget {
        constructor(url, options = {}) {
            super();
            if (options && options.type === "module") throw new DOMException("Workers de módulo indisponíveis.", "NotSupportedError");
            if (workerCount >= 64) throw new DOMException("Workers demais nesta página.", "QuotaExceededError");
            const href = resolveURL(String(url));
            const local = href.startsWith("blob:") || /^data:/i.test(href);
            if (!local && new URL(href).origin !== location.origin) throw new DOMException("Worker de outra origem.", "SecurityError");
            workerCount++;
            this.onmessage = null;
            this.onerror = null;
            this.onmessageerror = null;
            this._scope = new WorkerScope(this, href, options?.name);
            this._queue = [];
            this._started = false;
            const start = (source) => {
                if (this._scope._closed) return;
                this._scope._run(source);
                this._started = true;
                for (const data of this._queue.splice(0)) this._scope._later(() => this._scope._receive(data));
            };
            const text = scriptText(href);
            if (typeof text === "string") setTimeout(() => start(text), 0);
            else if (text === null) setTimeout(() => this._error(new DOMException("Script do worker indisponível.", "NetworkError")), 0);
            else if (!request({ kind: "script", url: href }, {
                done: (response) => {
                    if (response.error || response.body == null) this._error(new DOMException("Script do worker indisponível.", "NetworkError"));
                    else start(response.body);
                },
            })) setTimeout(() => this._error(new DOMException("Script do worker indisponível.", "NetworkError")), 0);
        }
        postMessage(data) {
            if (this._scope._closed) return;
            const copy = cloneValue(data);
            if (this._started) this._scope._later(() => this._scope._receive(copy));
            else if (this._queue.length < 4096) this._queue.push(copy);
        }
        terminate() { this._scope.close(); this._queue = []; }
        _receive(data) { deliver(this, new MessageEvent("message", { data })); }
        _error(error) { deliver(this, new ErrorEvent("error", { message: String(error?.message ?? error), error })); }
    }
    // WebSockets run in the browser process, which applies the same rules
    // as fetch; commands go out as effects and events come back as tasks.
    const sockets = new Map();
    let nextSocket = 1;
    class CloseEvent extends Event {
        constructor(type, init = {}) { super(type, init); this.code = init.code ?? 0; this.reason = init.reason ?? ""; this.wasClean = Boolean(init.wasClean); }
    }
    class WebSocket extends EventTarget {
        constructor(url, protocols = []) {
            super();
            let href;
            try { href = new URL(String(url), location.href); } catch (_) { throw new DOMException("Endereço WebSocket inválido.", "SyntaxError"); }
            if (href.protocol === "http:") href.protocol = "ws:";
            if (href.protocol === "https:") href.protocol = "wss:";
            if (!["ws:", "wss:"].includes(href.protocol) || href.hash) throw new DOMException("WebSocket exige ws: ou wss:.", "SyntaxError");
            const list = (typeof protocols === "string" ? [protocols] : Array.from(protocols ?? [], String));
            if (new Set(list).size !== list.length || list.some((item) => !/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(item))) {
                throw new DOMException("Subprotocolo inválido.", "SyntaxError");
            }
            this._id = nextSocket++;
            this.url = href.href;
            this.readyState = 0;
            this.protocol = "";
            this.extensions = "";
            this.bufferedAmount = 0;
            this.binaryType = "blob";
            this.onopen = this.onmessage = this.onerror = this.onclose = null;
            sockets.set(this._id, this);
            native.effect("socket", JSON.stringify({ Open: { id: this._id, url: this.url, protocols: list } }));
        }
        send(data) {
            if (this.readyState === 0) throw new DOMException("O WebSocket ainda está conectando.", "InvalidStateError");
            if (this.readyState !== 1) return;
            if (typeof data === "string") {
                native.effect("socket", JSON.stringify({ Text: { id: this._id, data } }));
                return;
            }
            let bytes;
            if (data instanceof ArrayBuffer) bytes = new Uint8Array(data);
            else if (ArrayBuffer.isView(data)) bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
            else if (data instanceof Blob) bytes = encoder.encode(data._text);
            else {
                native.effect("socket", JSON.stringify({ Text: { id: this._id, data: String(data) } }));
                return;
            }
            let binary = "";
            for (const byte of bytes) binary += String.fromCharCode(byte);
            native.effect("socket", JSON.stringify({ Binary: { id: this._id, data: btoa(binary) } }));
        }
        close(code, reason = "") {
            if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) throw new DOMException("Código de fechamento inválido.", "InvalidAccessError");
            if (encoder.encode(String(reason)).length > 123) throw new DOMException("Motivo longo demais.", "SyntaxError");
            if (this.readyState >= 2) return;
            this.readyState = 2;
            native.effect("socket", JSON.stringify({ Close: { id: this._id, code: code ?? 1000, reason: String(reason) } }));
        }
        _fire(event) { deliver(this, event); }
        _event(message) {
            switch (message.type) {
                case "open":
                    if (this.readyState !== 0) return;
                    this.readyState = 1;
                    this.protocol = message.protocol ?? "";
                    this._fire(new Event("open"));
                    break;
                case "text":
                case "binary": {
                    if (this.readyState !== 1) return;
                    let data = message.data;
                    if (message.type === "binary") {
                        const bytes = Uint8Array.from(atob(data), (ch) => ch.charCodeAt(0));
                        data = this.binaryType === "arraybuffer" ? bytes.buffer : new Blob([bytes]);
                    }
                    this._fire(new MessageEvent("message", { data, origin: new URL(this.url).origin }));
                    break;
                }
                case "error":
                    if (message.message) native.effect("error", `WebSocket ${this.url}: ${message.message}`.slice(0, 2000));
                    this._fire(new Event("error"));
                    break;
                case "close":
                    if (this.readyState === 3) return;
                    this.readyState = 3;
                    sockets.delete(this._id);
                    this._fire(new CloseEvent("close", { code: message.code, reason: message.reason, wasClean: message.clean }));
                    break;
            }
        }
    }
    Object.assign(WebSocket, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
    Object.assign(WebSocket.prototype, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
    global.CloseEvent = CloseEvent;
    function makeDocument(html, xmlRoot, asHtml) {
        const doc = Object.create(Document.prototype);
        const handle = native.create("apollo-document");
        if (handle == null) throw new DOMException("Limite de nós atingido.", "QuotaExceededError");
        fragments.add(handle);
        Object.defineProperty(doc, HANDLE, { value: handle });
        wrappers.set(handle, doc);
        if (xmlRoot) {
            insertNode(doc, document.createElement(String(xmlRoot)), null);
            return doc;
        }
        const nodes = html ? fragmentNodes(String(html)) : [];
        if (!asHtml) {
            for (const node of nodes) insertNode(doc, node, null);
            return doc;
        }
        let htmlEl = nodes.find((node) => node instanceof Element && node.localName === "html");
        if (!htmlEl) {
            htmlEl = document.createElement("html");
            const head = document.createElement("head");
            const body = document.createElement("body");
            for (const node of nodes) {
                if (node instanceof Element && node.localName === "head") {
                    for (const child of Array.from(node.childNodes)) head.appendChild(child);
                } else if (node instanceof Element && node.localName === "body") {
                    for (const child of Array.from(node.childNodes)) body.appendChild(child);
                } else {
                    body.appendChild(node);
                }
            }
            htmlEl.appendChild(head);
            htmlEl.appendChild(body);
        } else {
            if (!htmlEl.querySelector("head")) htmlEl.prepend(document.createElement("head"));
            if (!htmlEl.querySelector("body")) htmlEl.appendChild(document.createElement("body"));
        }
        insertNode(doc, htmlEl, null);
        return doc;
    }
    class DOMParser {
        parseFromString(text, type = "text/html") {
            const asHtml = !type || /html/i.test(String(type));
            return makeDocument(String(text), null, asHtml);
        }
    }
    class XMLSerializer { serializeToString(node) { return node.outerHTML ?? node.textContent ?? ""; } }

    const window = global;
    Object.setPrototypeOf(window, Object.create(EventTarget.prototype, { constructor: { value: function Window() {} } }));
    defineHandlers(Object.getPrototypeOf(window));
    const definitions = {
        window, self: window, globalThis: window, top: window, parent: window, frames: window,
        opener: null, frameElement: null, closed: false, length: 0, name: "", status: "",
        document, location, history, navigator, screen, performance, crypto, localStorage, sessionStorage,
        console: consoleMethods,
        customElements: { define() {}, get: () => undefined, whenDefined: () => new Promise(() => {}), upgrade() {} },
        visualViewport: Object.assign(new EventTarget(), { get width() { return viewportWidth; }, get height() { return viewportHeight; }, scale: 1, offsetLeft: 0, offsetTop: 0, get pageTop() { return scrollY; }, pageLeft: 0 }),
        isSecureContext: true, origin: currentURL.origin, crossOriginIsolated: false,
        devicePixelRatio: 1,
        Node, Element, HTMLElement, SVGElement, SVGSVGElement, Text, Comment, CharacterData, Document, HTMLDocument: Document,
        DocumentFragment, EventTarget, Event, CustomEvent, UIEvent, MouseEvent, PointerEvent, FocusEvent, KeyboardEvent,
        WheelEvent, TouchEvent, InputEvent, SubmitEvent, ProgressEvent, ErrorEvent, PopStateEvent, HashChangeEvent, MessageEvent,
        StorageEvent, PageTransitionEvent, PromiseRejectionEvent, DOMException, DOMRect, DOMRectReadOnly: DOMRect, DOMTokenList, NamedNodeMap, NodeList,
        HTMLCollection: NodeList, MutationObserver, WebKitMutationObserver: MutationObserver, IntersectionObserver,
        ResizeObserver, PerformanceObserver, URL, webkitURL: URL, URLSearchParams, Headers, Request, Response, fetch,
        XMLHttpRequest, FormData, Blob, File, TextEncoder, TextDecoder, AbortController, AbortSignal, MessageChannel,
        BroadcastChannel, Worker, WebSocket, DOMParser, XMLSerializer, Image, Option,
        Storage: Object, CSSStyleDeclaration: Object, ShadowRoot: class ShadowRoot {},
        CSS: { supports: () => false, escape: (value) => escapeName(value) },
        setTimeout: (callback, delay, ...args) => startTimer(callback, delay, args, false),
        setInterval: (callback, delay, ...args) => startTimer(callback, delay, args, true),
        clearTimeout: stopTimer,
        clearInterval: stopTimer,
        requestAnimationFrame,
        cancelAnimationFrame: (id) => { frames.delete(id); },
        requestIdleCallback: (callback) => startTimer(() => callback({ didTimeout: false, timeRemaining: () => 10 }), 50, [], false),
        cancelIdleCallback: stopTimer,
        queueMicrotask: (callback) => {
            if (typeof callback !== "function") throw new TypeError("Callback inválido.");
            microtask(() => guard(callback, global, []));
        },
        structuredClone: (value) => cloneValue(value),
        getComputedStyle,
        matchMedia,
        getSelection: () => ({ rangeCount: 0, toString: () => "", removeAllRanges() {}, addRange() {}, getRangeAt() { return document.createRange(); } }),
        scrollTo(x, y) {
            const target = typeof x === "object" && x ? x.top : y;
            if (target !== undefined && Number.isFinite(Number(target))) native.effect("scroll", String(Math.max(0, Math.round(Number(target)))));
        },
        scrollBy(x, y) {
            const delta = typeof x === "object" && x ? x.top : y;
            if (delta !== undefined) definitions.scrollTo(0, scrollY + Number(delta));
        },
        scroll(x, y) { definitions.scrollTo(x, y); },
        alert() {}, confirm: () => false, prompt: () => null, print() {},
        open: () => null, close() {}, focus() {}, blur() {}, stop() {}, moveTo() {}, resizeTo() {},
        postMessage(data) {
            setTimeout(() => window.dispatchEvent(new MessageEvent("message", { data, origin: currentURL.origin, source: window })), 0);
        },
        atob, btoa,
        reportError: report,
    };
    for (const [key, value] of Object.entries(definitions)) {
        Object.defineProperty(window, key, { value, writable: true, configurable: true, enumerable: false });
    }
    for (const [key, getter] of Object.entries({
        innerWidth: () => viewportWidth, innerHeight: () => viewportHeight,
        outerWidth: () => viewportWidth, outerHeight: () => viewportHeight,
        scrollX: () => 0, scrollY: () => scrollY, pageXOffset: () => 0, pageYOffset: () => scrollY,
        screenX: () => 0, screenY: () => 0, screenLeft: () => 0, screenTop: () => 0,
        event: () => undefined,
    })) {
        Object.defineProperty(window, key, { get: getter, set(value) { Object.defineProperty(window, key, { value, writable: true, configurable: true }); }, configurable: true });
    }
    // Named access to elements by id is not provided; scripts use getElementById.
    for (const [key, value] of Object.entries({ Window: Object.getPrototypeOf(window).constructor })) global[key] = value;

    function fire(target, type, init = {}, EventClass = Event) {
        const event = new EventClass(type, init);
        return dispatchOn(target, event, pathOf(target));
    }

    // ---------------------------------------------------------- dispatch

    return (type, argument, x, y) => {
        switch (type) {
            case "current":
                currentScript = argument >= 0 ? wrap(argument) : null;
                if (argument >= 0) started.add(argument);
                return "";
            case "start":
                // Scripts in the original page: they already ran or will run in order.
                for (const handle of native.select(0, "script", false) ?? []) started.add(handle);
                return "";
            case "ready":
                if (readyState !== "loading") return "";
                readyState = "interactive";
                fire(document, "readystatechange");
                fire(document, "DOMContentLoaded", { bubbles: true });
                readyState = "complete";
                fire(document, "readystatechange");
                fire(window, "load");
                fire(window, "pageshow", {}, PageTransitionEvent);
                observationRequested = true;
                return "";
            case "timer":
                for (const id of JSON.parse(argument)) fireTimer(id);
                return "";
            case "sockets":
                for (const message of JSON.parse(argument)) sockets.get(message.id)?._event(message);
                return "";
            case "response": {
                for (const response of JSON.parse(argument)) {
                    const callbacks = pending.get(response.id);
                    pending.delete(response.id);
                    if (callbacks) guard(callbacks.done, null, [response]);
                }
                return "";
            }
            case "click": {
                const target = wrap(argument);
                if (!target) return "";
                const init = { bubbles: true, cancelable: true, view: window, clientX: x, clientY: y - scrollY, pageX: x, pageY: y, button: 0, buttons: 1 };
                fire(target, "pointerdown", init, PointerEvent);
                const down = fire(target, "mousedown", init, MouseEvent);
                if (down) {
                    const focusable = target.closest("input, textarea, select, button, a[href], [tabindex]") ?? fieldUnder(target);
                    if (focusable && !focusable.disabled) focusable.focus();
                }
                fire(target, "pointerup", Object.assign({}, init, { buttons: 0 }), PointerEvent);
                fire(target, "mouseup", Object.assign({}, init, { buttons: 0 }), MouseEvent);
                const proceed = fire(target, "click", Object.assign({}, init, { buttons: 0, detail: 1 }), MouseEvent);
                if (!proceed) return "";
                return activateElement(target);
            }
            case "input": {
                const data = JSON.parse(argument);
                const target = wrap(data.handle);
                if (!target || !target.isConnected) return "";
                if (activeElement !== target) target.focus();
                const previous = target.value;
                const next = String(data.value ?? "");
                if (next !== previous) {
                    const proto = target instanceof global.HTMLTextAreaElement
                        ? global.HTMLTextAreaElement.prototype
                        : target instanceof global.HTMLSelectElement
                            ? global.HTMLSelectElement.prototype
                            : global.HTMLInputElement.prototype;
                    const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
                    if (descriptor && descriptor.set) descriptor.set.call(target, next);
                    else target.value = next;
                    const inserted = next.length > previous.length && next.startsWith(previous)
                        ? next.slice(previous.length)
                        : null;
                    const inputType = next.length < previous.length ? "deleteContentBackward" : "insertText";
                    fire(target, "input", { bubbles: true, cancelable: false, composed: true, data: inserted, inputType }, InputEvent);
                }
                if (data.change) {
                    fire(target, "change", { bubbles: true, cancelable: false }, Event);
                    if (!data.enter) target.blur();
                }
                if (data.enter) {
                    const keyInit = {
                        bubbles: true,
                        cancelable: true,
                        composed: true,
                        view: window,
                        key: "Enter",
                        code: "Enter",
                        keyCode: 13,
                        which: 13,
                        charCode: 13,
                    };
                    const down = fire(target, "keydown", keyInit, KeyboardEvent);
                    if (down) fire(target, "keypress", keyInit, KeyboardEvent);
                    fire(target, "keyup", keyInit, KeyboardEvent);
                    if (down && target.localName === "input") {
                        const form = target.form;
                        if (form) form.requestSubmit(defaultSubmitter(form));
                    }
                }
                return "";
            }
            case "scroll":
                if (Number(argument) === scrollY) return "";
                scrollY = Number(argument);
                fire(document, "scroll", { bubbles: true });
                fire(window, "scroll");
                observationRequested = true;
                return "";
            case "resize":
                viewportWidth = Number(argument);
                viewportHeight = Number(x);
                fire(window, "resize");
                observationRequested = true;
                return "";
            case "observe":
                if (observationRequested || intersectionObservers.size || resizeObservers.size) observe();
                return "";
            case "pending":
                return String(pending.size);
            default:
                return "";
        }
    };
})
