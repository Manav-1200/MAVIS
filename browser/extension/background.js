// browser/extension/background.js
// MAVIS's extension: tells MAVIS which tabs are open (title and site only)
// and switches to, closes or mutes one when MAVIS asks. It never reads a
// page, and never opens or changes anything else.

const api = globalThis.browser ?? globalThis.chrome;

// The native messaging host the installer registers: `mavis-bridge`.
const HOST = "mavis.bridge";

let port = null;

// The site only ("x.test"), never the whole address.
function site(url) {
    try {
        const u = new URL(url);
        return u.protocol.startsWith("http") ? u.hostname.replace(/^www\./, "") : "";
    } catch {
        return "";
    }
}

// The browser's own name ("Brave", "Chrome", "Firefox").
function brand() {
    const brands = navigator.userAgentData?.brands?.map((b) => b.brand) ?? [];
    const named = brands.find((b) => !/chromium|not.?a.?brand/i.test(b));
    if (named) return named.replace(/^Google /, "");
    if (/firefox/i.test(navigator.userAgent)) return "Firefox";
    return "the browser";
}

// Reach MAVIS. If it isn't running, the alarm tries again shortly.
function connect() {
    if (port) return;
    try {
        port = api.runtime.connectNative(HOST);
    } catch {
        port = null;
        return;
    }
    port.onMessage.addListener(answer);
    port.onDisconnect.addListener(() => {
        port = null;
    });
    port.postMessage({ type: "hello", browser: brand() });
    front();
}

// What MAVIS asks: the tabs, or one thing done to one tab.
async function answer(request) {
    const reply = { id: request.id, ok: true };
    try {
        switch (request.op) {
            case "list": {
                const tabs = await api.tabs.query({});
                reply.tabs = tabs.map((t) => ({
                    id: t.id,
                    title: t.title ?? "",
                    site: site(t.url ?? ""),
                    active: !!t.active,
                    audible: !!t.audible,
                }));
                break;
            }
            case "activate": {
                const tab = await api.tabs.update(request.tab, { active: true });
                await api.windows.update(tab.windowId, { focused: true });
                break;
            }
            case "close":
                await api.tabs.remove(request.tab);
                break;
            case "mute":
            case "unmute":
                await api.tabs.update(request.tab, { muted: request.op === "mute" });
                break;
            default:
                throw new Error("MAVIS asked for something this extension doesn't do");
        }
    } catch (e) {
        reply.ok = false;
        reply.error = String(e?.message ?? e);
    }
    port?.postMessage(reply);
}

// The tab in front, whenever it changes: what they're looking at.
async function front() {
    if (!port) return;
    const [tab] = await api.tabs.query({ active: true, lastFocusedWindow: true });
    if (tab) port?.postMessage({ type: "front", title: tab.title ?? "", site: site(tab.url ?? "") });
}

api.tabs.onActivated.addListener(front);
api.tabs.onUpdated.addListener((_, change, tab) => {
    if (tab.active && (change.title || change.url)) front();
});
api.windows.onFocusChanged.addListener(front);

api.alarms.create("mavis", { periodInMinutes: 0.5 });
api.alarms.onAlarm.addListener(connect);
api.runtime.onStartup.addListener(connect);
api.runtime.onInstalled.addListener(connect);
connect();