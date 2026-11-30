((read, write, schedule, cancel) => {
    "use strict";
    const elements = new Map();
    const listeners = new Map();
    const readyListeners = new Set();
    let readyState = "loading";
    const timeouts = new Map();
    const document = Object.freeze({
        get readyState() { return readyState; },
        getElementById(value) {
            const id = String(value);
            if (read(id, "text") == null) return null;
            if (!elements.has(id)) {
                elements.set(id, {
                    id,
                    onclick: null,
                    get textContent() { return read(id, "text"); },
                    set textContent(value) { write(id, "text", String(value)); },
                    get className() { return read(id, "class"); },
                    set className(value) { write(id, "class", String(value)); },
                    addEventListener(type, listener) {
                        if (type !== "click" || typeof listener !== "function") return;
                        if (!listeners.has(id)) listeners.set(id, new Set());
                        listeners.get(id).add(listener);
                    },
                    removeEventListener(type, listener) {
                        if (type === "click") listeners.get(id)?.delete(listener);
                    },
                });
            }
            return elements.get(id);
        },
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
        const target = document.getElementById(id);
        if (!target) return;
        const event = Object.freeze({ type: "click", target, currentTarget: target });
        if (typeof target.onclick === "function") target.onclick.call(target, event);
        for (const listener of Array.from(listeners.get(id) ?? [])) {
            if (listeners.get(id)?.has(listener)) listener.call(target, event);
        }
    };
})
