((read, write) => {
    "use strict";
    const elements = new Map();
    const listeners = new Map();
    const readyListeners = new Set();
    let readyState = "loading";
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
    return (type, id) => {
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
