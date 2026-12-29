"use strict";
const $ = (id) => document.getElementById(id);
const caption = $("caption"),
  hint = $("hint"),
  toggle = $("toggle"),
  sample = $("sample"),
  restore = $("restore");
const points = [6, 10, 17, 12, 22, 35, 21, 13, 26, 44, 54, 36, 19, 30, 41, 23, 13, 19, 11, 7, 5];
const bars = points.map((h) => {
  const bar = document.createElement("i");
  bar.style.setProperty("--height", h + "px");
  $("wave").append(bar);
  return bar;
});
const linkNames = {
  live: "G2 connected",
  preview: "Connect G2",
  connecting: "Connecting G2",
  stopping: "Releasing G2",
  missing: "Mac preview",
  error: "Reconnect G2",
  paused: "Display paused",
};
let current = null,
  status = {},
  lastText = "",
  problem = "",
  finished = "",
  polling = false;
let mode = "idle",
  language = "en",
  changing = false;
const target = $("target");
const names = { en: "English", ko: "Korean" };
const menuHint = () => (status.highlight ? "Swipe to choose · Tap for " + names[status.highlight] : "");
function selected(code) {
  if (!names[code]) return;
  if (language !== code) {
    lastText = "";
    finished = "";
  }
  language = code;
  target.value = code;
  caption.lang = code;
}
target.onchange = async () => {
  const code = target.value;
  changing = true;
  try {
    const res = await fetch("/language", {
      method: "POST",
      headers: { "Content-Type": "text/plain" },
      body: code,
    });
    if (!res.ok) throw Error();
    selected(code);
    problem = "";
    status.highlight = null;
    view();
  } catch {
    target.value = language;
    problem = "Could not change language.";
  } finally {
    changing = false;
    sync();
  }
};
$("glasses").onclick = async () => {
  $("glasses").disabled = true;
  try {
    const res = await fetch("/connect", { method: "POST" });
    if (!res.ok) throw Error();
    problem = "";
  } catch {
    problem = "Open G2 Primitives on port 7820, then connect.";
  }
  sync();
};
function wave(level = null) {
  const k = performance.now() / 151;
  for (const [i, b] of bars.entries()) {
    b.style.height =
      level === null
        ? ""
        : Math.round(4 + Math.min(1, level * 13) * (0.58 + 0.42 * Math.cos(k + i * 0.9)) * points[i]) +
          "px";
  }
}
function view(next = mode) {
  mode = next;
  document.body.dataset.mode = mode;
  const idle = mode === "idle";
  const busy = idle && status.busy;
  const pending = mode === "connecting";
  const active = mode === "running";
  toggle.querySelector("span").textContent = pending
    ? "Cancel"
    : active
      ? "Stop"
      : idle
        ? "Start translating"
        : "Finishing…";
  toggle.disabled = !!busy || mode === "finishing";
  sample.hidden = !(idle && status.sample && !status.restore) || !!busy;
  restore.hidden = !(idle && status.restore) || !!busy;
  caption.classList.toggle("has-text", !!lastText);
  caption.textContent =
    lastText ||
    (idle
      ? "Live translation"
      : pending
        ? "Connecting…"
        : active
          ? current.sample
            ? "Translating…"
            : "Listening…"
          : "Finishing…");
  hint.classList.toggle("error", !!problem);
  if (!active) {
    hint.textContent =
      problem ||
      menuHint() ||
      (busy
        ? "Translation is running in another tab."
        : pending
          ? "Preparing " + names[language] + " subtitles"
          : mode === "finishing"
            ? "Waiting for the final words"
            : finished ||
              (status.link === "live"
                ? "Double-tap the G2 to choose a language"
                : names[language] + " subtitles from your Mac microphone"));
  } else tick();
  $("privacy").textContent = idle
    ? "Audio goes to OpenAI only while translating."
    : current.sample
      ? current.sampleName + " sample · Microphone off"
      : mode === "finishing"
        ? "Microphone off"
        : "Mac microphone · OpenAI · 10 min limit";
  if (!active) wave();
}
async function sync() {
  if (polling) return;
  polling = true;
  try {
    const res = await fetch("/status", { cache: "no-store", signal: AbortSignal.timeout(3500) });
    if (!res.ok) throw Error();
    status = await res.json();
  } catch {
    status = { link: "missing", busy: true, offline: true };
  } finally {
    polling = false;
  }
  if (!changing && (!current || mode === "connecting")) selected(status.target);
  $("glasses").disabled = !["preview", "error"].includes(status.link);
  $("glasses").dataset.link = status.link;
  $("link").textContent = status.offline ? "Server offline" : linkNames[status.link] || "Mac preview";
  if (!current) {
    view();
    if (status.offline) hint.textContent = "Local translation server unavailable.";
  }
}
function tick() {
  if (!current || mode !== "running") return;
  const elapsed = Math.floor((performance.now() - current.started) / 1000);
  const timer = [Math.floor(elapsed / 60), elapsed % 60]
    .map((n) => String(n).padStart(2, "0"))
    .join(":");
  const label = current.sample
    ? current.sampleName + " sample"
    : elapsed > 5 && !current.heard
      ? "No sound detected"
      : "Listening";
  hint.textContent = menuHint() || label + "  ·  " + timer;
}
function shutInput(s) {
  clearTimeout(s.tail);
  if (s.processor) s.processor.port.onmessage = null;
  s.stream?.getTracks().forEach((t) => {
    t.onended = null;
    t.stop();
  });
  if (s.source) {
    s.source.onended = null;
    s.source.disconnect();
  }
  s.processor?.disconnect();
  if (s.ctx && s.ctx.state !== "closed") s.ctx.close().catch(() => {});
  s.ctx = null;
}
function end(s, message = "") {
  if (s !== current) return;
  current = null;
  shutInput(s);
  clearTimeout(s.deadline);
  if (s.ws && s.ws.readyState < 2) s.ws.close();
  problem = message;
  finished = message
    ? ""
    : s.cancelled
      ? ""
      : lastText
        ? "Translation stopped"
        : "No translation received. Try speaking a little closer.";
  status.busy = false;
  view("idle");
  sync();
}
function stop() {
  const s = current;
  if (!s || mode === "finishing") return;
  if (mode === "connecting") {
    s.cancelled = true;
    end(s);
    return;
  }
  shutInput(s);
  view("finishing");
  if (s.ws.readyState === WebSocket.OPEN) s.ws.send("stop");
  else end(s, "Connection lost. Start again.");
}
async function macInput() {
  const constraints = {
    channelCount: 1,
    echoCancellation: false,
    noiseSuppression: false,
    autoGainControl: true,
  };
  const options = await navigator.mediaDevices.enumerateDevices();
  const mac = options.find(
    (d) =>
      d.kind === "audioinput" &&
      /MacBook|Mac mini|Mac Studio|iMac|Built.in Microphone|Mac microphone/i.test(d.label) &&
      d.deviceId !== "default",
  );
  if (mac) constraints.deviceId = { ideal: mac.deviceId };
  return navigator.mediaDevices.getUserMedia({ audio: constraints, video: false });
}
async function start(useSample) {
  if (current || status.busy) return;
  const s = (current = {
    sample: useSample,
    sampleName: language === "en" ? "Korean" : "English",
    heard: false,
    started: 0,
  });
  problem = finished = lastText = "";
  view("connecting");
  try {
    s.ctx = new AudioContext({ sampleRate: 24000, latencyHint: "interactive" });
    if (s.ctx.sampleRate !== 24000 || !s.ctx.audioWorklet) throw Error("unsupported");
    const resume = s.ctx.resume();
    const module = s.ctx.audioWorklet.addModule("/pcm.js");
    if (useSample) {
      const res = await fetch("/sample.wav");
      if (!res.ok) throw Error("sample");
      const data = await res.arrayBuffer();
      if (current !== s) return;
      const buffer = await s.ctx.decodeAudioData(data);
      if (current !== s) return;
      s.source = s.ctx.createBufferSource();
      s.source.buffer = buffer;
      s.source.onended = () => {
        if (current === s)
          s.tail = setTimeout(() => {
            if (current === s) stop();
          }, 850);
      };
    } else {
      const stream = await macInput();
      if (current !== s) {
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      s.stream = stream;
      stream.getAudioTracks()[0].onended = () => end(s, "Microphone disconnected.");
      s.source = s.ctx.createMediaStreamSource(stream);
    }
    await Promise.all([resume, module]);
    if (current !== s) return;
    const ws = (s.ws = new WebSocket("ws://" + location.host + "/live"));
    s.deadline = setTimeout(() => end(s, "Taking too long to connect. Try again."), 17000);
    ws.onopen = () => {
      if (s === current) ws.send("start");
    };
    ws.onmessage = ({ data }) => {
      if (current !== s) return;
      const event = JSON.parse(data);
      switch (event.type) {
        case "ready":
          selected(event.target);
          clearTimeout(s.deadline);
          s.started = performance.now();
          view("running");
          // Do not enqueue silence while waiting for the remote handshake.
          try {
            s.processor = new AudioWorkletNode(s.ctx, "caption-input", {
              channelCount: 1,
              channelCountMode: "explicit",
              numberOfOutputs: 1,
              outputChannelCount: [1],
            });
            s.processor.onprocessorerror = () => end(s, "Audio input stopped. Start again.");
          } catch {
            end(s, "Could not prepare audio input.");
            return;
          }
          s.processor.port.onmessage = ({ data: { pcm, level } }) => {
            if (current !== s || mode !== "running" || ws.readyState !== WebSocket.OPEN) return;
            if (ws.bufferedAmount > 72000) {
              end(s, "Audio is falling behind. Start again.");
              return;
            }
            if (level > 0.004) s.heard = true;
            ws.send(pcm);
            wave(level);
          };
          s.source.connect(s.processor);
          s.processor.connect(s.ctx.destination);
          if (useSample) s.source.start();
          break;
        case "language":
          selected(event.target);
          status.highlight = null;
          view();
          break;
        case "caption":
          lastText = event.text;
          caption.classList.add("has-text");
          caption.textContent = lastText;
          break;
        case "finishing":
          shutInput(s);
          view("finishing");
          break;
        case "done":
          end(s);
          break;
        case "error":
          end(s, event.message);
          break;
      }
    };
    ws.onerror = () => end(s, "Unable to connect. Check the local server and try again.");
    ws.onclose = () => end(s, "Session disconnected. Start again to reconnect.");
  } catch (e) {
    const msg =
      e.name === "NotAllowedError"
        ? "Allow microphone access in this tab, then try again."
        : e.name === "NotFoundError"
          ? "No microphone found. Check your Mac’s sound input."
          : e.message === "unsupported"
            ? "This browser needs support for 24 kHz microphone audio."
            : useSample
              ? "The audio sample could not load."
              : "Could not open the Mac microphone. Check its privacy settings.";
    end(s, msg);
  }
}
toggle.onclick = () => (current ? stop() : start(false));
sample.onclick = () => start(true);
restore.onclick = async () => {
  if (current) return;
  restore.disabled = true;
  try {
    const res = await fetch("/restore", { method: "POST" });
    if (!res.ok) throw Error();
    lastText = problem = finished = "";
    status.restore = false;
  } catch {
    problem = "The display has already changed.";
  }
  restore.disabled = false;
  view("idle");
  sync();
};
window.addEventListener("pagehide", () => {
  if (current) {
    current.cancelled = true;
    end(current);
  }
});
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && current) {
    e.preventDefault();
    stop();
  }
});
setInterval(tick, 500);
setInterval(sync, 850);
sync();
