((read, write, lookup, select, schedule, cancel) => {
    "use strict";
    const elements = new Map();
    const listeners = new Map();
    const readyListeners = new Set();
    let readyState = "loading";
    const timeouts = new Map();
    function element(handle) {
        if (handle == null) return null;
        if (!elements.has(handle)) {
            elements.set(handle, {
                onclick: null,
                get isConnected() { return read(handle, "text") != null; },
                get textContent() { return read(handle, "text") ?? null; },
                set textContent(value) { write(handle, "text", String(value)); },
                get className() { return read(handle, "class") ?? ""; },
                set className(value) { write(handle, "class", String(value)); },
                addEventListener(type, listener) {
                    if (type !== "click" || typeof listener !== "function") return;
                    if (!listeners.has(handle)) listeners.set(handle, new Set());
                    listeners.get(handle).add(listener);
                },
                removeEventListener(type, listener) {
                    if (type === "click") listeners.get(handle)?.delete(listener);
                },
            });
        }
        return elements.get(handle);
    }
    function query(selector) {
        const matches = select(String(selector));
        if (matches == null) throw new SyntaxError("Seletor CSS inválido ou fora do subconjunto.");
        return matches;
    }
    const document = Object.freeze({
        get readyState() { return readyState; },
        getElementById(value) { return element(lookup(String(value))); },
        querySelector(selector) { return element(query(selector)[0]); },
        querySelectorAll(selector) { return query(selector).map(element); },
        addEventListener(type, listener) {
            if (type === "DOMContentLoaded" && readyState !== "complete" && typeof listener === "function") {
                readyListeners.add(listener);
            }
        },
        removeEventListener(type, listener) {
            if (type === "DOMContentLoaded") readyListeners.delete(listener);
        },
    });
    Object.defineProperty(globalThis, "document", { value: document });
    globalThis.setTimeout = (callback, delay = 0, ...args) => {
        if (typeof callback !== "function") throw new TypeError("Callback de timer inválido.");
        const ms = Math.trunc(Math.max(0, Math.min(60000, Number(delay) || 0)));
        const id = schedule(ms);
        if (id === 0) throw new RangeError("Limite de timers ativos.");
        timeouts.set(id, { callback, args });
        return id;
    };
    globalThis.clearTimeout = (value) => {
        const id = Number(value);
        if (timeouts.delete(id)) cancel(id);
    };
    return (type, id) => {
        if (type === "timer") {
            const key = Number(id);
            const task = timeouts.get(key);
            timeouts.delete(key);
            if (task) Reflect.apply(task.callback, globalThis, task.args);
            return;
        }
        if (type === "DOMContentLoaded") {
            if (readyState !== "loading") return;
            readyState = "interactive";
            const event = Object.freeze({ type, target: document, currentTarget: document });
            for (const listener of Array.from(readyListeners)) {
                if (readyListeners.has(listener)) listener.call(document, event);
            }
            readyListeners.clear();
            readyState = "complete";
            return;
        }
        const handle = lookup(id);
        const target = element(handle);
        if (!target) return;
        const event = Object.freeze({ type: "click", target, currentTarget: target });
        if (typeof target.onclick === "function") target.onclick.call(target, event);
        for (const listener of Array.from(listeners.get(handle) ?? [])) {
            if (listeners.get(handle)?.has(listener)) listener.call(target, event);
        }
    };
})
