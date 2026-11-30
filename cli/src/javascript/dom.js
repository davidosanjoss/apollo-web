((readText, writeText) => {
    "use strict";
    const elements = new Map();
    const listeners = new Map();
    const document = Object.freeze({
        getElementById(value) {
            const id = String(value);
            if (readText(id) == null) return null;
            if (!elements.has(id)) {
                elements.set(id, {
                    id,
                    onclick: null,
                    get textContent() { return readText(id); },
                    set textContent(value) { writeText(id, String(value)); },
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
    });
    Object.defineProperty(globalThis, "document", { value: document });
    return (id) => {
        const target = document.getElementById(id);
        if (!target) return;
        const event = Object.freeze({ type: "click", target, currentTarget: target });
        if (typeof target.onclick === "function") target.onclick.call(target, event);
        for (const listener of Array.from(listeners.get(id) ?? [])) listener.call(target, event);
    };
})
