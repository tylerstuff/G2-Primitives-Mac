"use strict";
const $ = (q) => document.querySelector(q),
  all = (q) => [...document.querySelectorAll(q)];
const icons = {
  folder: "M3 5h7l2 2h9v12H3zM3 10h18",
  stack: "m12 3 10 5-10 5L2 8zM2 12l10 5 10-5M2 16l10 5 10-5",
  code: "m7 7-5 5 5 5m10-10 5 5-5 5m-3-13-4 16",
  bluetooth: "m5 6 14 12-7 4V2l7 4L5 18",
  grid: "M3 3h18v18H3zM3 9h18M9 3v18M3 15h18M15 3v18",
  download: "M12 3v13m-5-5 5 5 5-5M4 16v4h16v-4",
  expand: "M4 9V4h5m6 0h5v5m0 6v5h-5M9 20H4v-5",
  plus: "M12 4v16M4 12h16",
  type: "M5 8V4h14v4m-7-3v15m-4 0h8",
  list: "M9 5h12M9 12h12M9 19h12M3 5h1m-1 7h1m-1 7h1",
  trash: "M4 6h16M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7M14 10v7",
  tap: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M14 12a2 2 0 1 1-4 0 2 2 0 0 1 4 0",
  double: "M14 12a6 6 0 1 1-12 0 6 6 0 0 1 12 0M14 6a6.3 6.3 0 1 1 0 12",
  up: "M12 20V4m-7 7 7-7 7 7",
  down: "M12 4v16m-7-7 7 7 7-7",
  hold: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 7v5l4 2",
  release: "M19 6a9 9 0 1 1-14 0M12 12V2m-4 4 4-4 4 4",
  close: "M6 6l12 12M6 18 18 6",
};
function make(tag, text, cls) {
  const el = document.createElement(tag);
  if (text != null) el.textContent = text;
  if (cls) el.className = cls;
  return el;
}
function icon(key) {
  const i = make("i");
  i.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="' + icons[key] + '"/></svg>';
  return i;
}
for (const i of all("[data-symbol]")) i.replaceWith(icon(i.dataset.symbol));
const canvas = $("canvas"),
  ctx = canvas.getContext("2d"),
  fields = ["x", "y", "width", "height", "border", "padding", "border_color", "border_radius"];
const measure = new TextEncoder();
let state,
  catalog,
  current = null,
  kind = "text",
  source = "right",
  showGuides = false,
  drag = null,
  dirty = false;
const byId = (id) => state.page.layers.find((l) => l.id === id);
const firstFree = () => {
  let id = 1;
  while (byId(id)) id++;
  return id;
};
const rectFields = fields.slice(0, 4);
function fail(msg) {
  $("#error").textContent = msg;
  $("#error").hidden = !msg;
}
function mark(selector, key, value) {
  for (const el of all(selector)) el.setAttribute("aria-pressed", String(el.dataset[key] === value));
}
function selection() {
  const content = $("#content").value;
  return {
    id: current ?? firstFree(),
    rect: Object.fromEntries(rectFields.map((k) => [k, $("#" + k).valueAsNumber])),
    ...Object.fromEntries(fields.slice(4).map((k) => [k, $("#" + k).valueAsNumber])),
    body:
      kind === "text"
        ? { kind, text: content }
        : {
            kind,
            items: content
              .split("\n")
              .map((s) => s.trim())
              .filter(Boolean),
          },
  };
}
function lengthLabel() {
  if (!state) return;
  const body = selection().body;
  const overlong = body.kind === "list" ? body.items.findIndex((s) => measure.encode(s).length > 63) : -1;
  $("#length").textContent =
    kind === "text" ? measure.encode(body.text).length + " / 999 bytes" : body.items.length + " / 20 rows";
  if (overlong >= 0) $("#length").textContent = "Row " + (overlong + 1) + " exceeds 63 bytes";
  $("#apply").disabled =
    kind === "text"
      ? !body.text.trim() || measure.encode(body.text).length > 999
      : !body.items.length || body.items.length > 20 || overlong >= 0;
}
function edit(id = null, mode = "text") {
  current = id;
  dirty = false;
  const layer = byId(id);
  kind = layer?.body.kind ?? mode;
  const maxY = Math.max(0, ...state.page.layers.map((l) => l.rect.y + l.rect.height + 6));
  const height = kind === "list" ? 156 : 64;
  const rect = layer?.rect ?? {
    x: 32,
    y: state.page.layers.length ? (maxY + height <= 288 ? maxY : 16) : kind === "text" ? 88 : 32,
    width: 512,
    height,
  };
  for (const k of fields) $("#" + k).value = rect[k] ?? layer?.[k] ?? (k === "border_color" ? 15 : 0);
  $("#content").value = layer ? (kind === "text" ? layer.body.text : layer.body.items.join("\n")) : "";
  $("#content").placeholder = kind === "text" ? "Enter text for the lenses" : "One item per line";
  $("#caption").textContent = kind === "text" ? "Content" : "Items · one per line";
  $("#edit-title").textContent = layer ? "Edit layer " + id : "New layer";
  $("#apply").textContent = layer ? "Apply changes" : "Add " + kind;
  $("#remove").hidden = !layer;
  $("#cancel").hidden = !layer && !state.page.layers.length;
  $("#capture").checked = !state.focus || state.focus === id;
  $("#capture").disabled = $("#capture").checked;
  $("#hint").textContent = layer
    ? "Drag in the preview to move this layer."
    : state.page.layers.length
      ? "Choose a position or drag the new layer after adding it."
      : "Add a layer, then drag it in the preview.";
  mark("[data-kind]", "kind", kind);
  lengthLabel();
  renderLayers();
  paint();
}
function renderLayers() {
  const layers = state.page.layers;
  $("#count").textContent = layers.length + " / 8";
  $("#new").disabled = layers.length >= 8;
  $("#clear").disabled = !layers.length;
  $("#layers").replaceChildren(
    ...layers.map((l) => {
      const b = make("button", null, "layer");
      b.setAttribute("aria-pressed", String(l.id === current));
      const label = l.body.kind === "text" ? l.body.text.split("\n")[0] : l.body.items.join(" · ");
      b.append(
        icon(l.body.kind),
        make("span", label || "Empty text"),
        make("small", (state.focus === l.id ? "Input · " : "") + "#" + l.id),
      );
      b.title = l.body.kind + " " + l.id + " · " + l.rect.width + " × " + l.rect.height;
      b.onclick = () => edit(l.id);
      return b;
    }),
  );
}
function paint(guides = showGuides) {
  if (!state) return;
  ctx.fillStyle = "#000";
  ctx.fillRect(0, 0, 576, 288);
  if (guides) {
    ctx.fillStyle = "#192b22";
    for (let x = 0; x < 576; x += 24) for (let y = 0; y < 288; y += 24) ctx.fillRect(x, y, 2, 2);
  }
  ctx.font = "400 25px -apple-system, sans-serif";
  ctx.textBaseline = "alphabetic";
  for (const layer of state.page.layers) {
    const r = drag?.id === layer.id ? drag.rect : layer.rect;
    const { x, y, width: w, height: h } = r;
    const pad = layer.border + layer.padding;
    const left = x + pad,
      top = y + pad,
      width = w - 2 * pad,
      height = h - 2 * pad;
    ctx.save();
    ctx.beginPath();
    ctx.rect(x, y, w, h);
    ctx.clip();
    ctx.strokeStyle = ctx.fillStyle = "#a2ffb5";
    if (layer.border) {
      const half = layer.border / 2;
      ctx.save();
      ctx.lineWidth = layer.border;
      const level = (layer.border_color ?? 15) / 15;
      ctx.strokeStyle = "rgb(" + [162, 255, 181].map((n) => Math.round(n * level)).join(",") + ")";
      ctx.beginPath();
      ctx.roundRect(x + half, y + half, w - layer.border, h - layer.border, layer.border_radius ?? 0);
      ctx.stroke();
      ctx.restore();
    }
    ctx.save();
    ctx.beginPath();
    ctx.rect(left, top, width, height);
    ctx.clip();
    if (layer.body.kind === "text") {
      let baseline = top + 25;
      for (const row of layer.body.text.split("\n")) {
        let line = "";
        for (const ch of row) {
          if (line && ctx.measureText(line + ch).width > width) {
            ctx.fillText(line, left, baseline);
            line = "";
            baseline += 33;
          }
          line += ch;
        }
        ctx.fillText(line, left, baseline);
        baseline += 33;
        if (baseline > top + height + 22) break;
      }
    } else {
      const selected = state.selection[layer.id] ?? 0;
      const count = Math.max(1, Math.floor(height / 38)),
        offset = Math.max(0, selected - count + 1);
      const rowH = Math.min(height, 38);
      layer.body.items.slice(offset, offset + count).forEach((s, i) => {
        const ry = top + rowH * i;
        if (selected === offset + i && state.focus === layer.id) {
          ctx.lineWidth = 1.5;
          ctx.strokeRect(left + 1, ry + 1, width - 2, rowH - 2);
        }
        ctx.fillText(s, left + 8, ry + rowH / 2 + 8);
      });
    }
    ctx.restore();
    if (guides || drag?.id === layer.id) {
      ctx.strokeStyle = layer.id === current ? "#57ccfd" : "#637f91";
      ctx.lineWidth = 1;
      ctx.setLineDash([6, 4]);
      ctx.strokeRect(x + 0.5, y + 0.5, w - 1, h - 1);
    }
    ctx.restore();
  }
  canvas.classList.toggle("can-move", !!state.page.layers.length);
}
const origins = { left: "Left temple", right: "Right temple", ring: "R1 ring", unknown: "G2" };
function message(e) {
  switch (e.type) {
    case "input":
      return (
        origins[e.source] +
        " · " +
        e.kind.replaceAll("_", " ") +
        (e.index != null ? " · row " + (e.index + 1) : "") +
        (e.held_ms != null ? " · " + e.held_ms + " ms" : "")
      );
    case "link":
      return "G2 · " + e.state;
    case "display":
      return (
        (e.mode === "layout" ? "Layout changed" : "Text updated · " + e.layers.join(", ")) +
        " · " +
        e.estimated_bytes +
        " B"
      );
    case "ack":
      return (
        e.receipt.ack_ms + " ms · " + e.receipt.writes + (e.receipt.writes === 1 ? " write" : " writes")
      );
    case "status":
      return "Device settings received";
    case "subscription":
      return e.interval_ms ? "Motion · " + e.interval_ms + " ms" : "Motion off";
    default:
      return e.type;
  }
}
function renderEvents() {
  const events = state.events;
  $("#seq").textContent = events.length;
  $("#clear-events").disabled = !events.length;
  $("#rows").replaceChildren(
    ...events.map((e) => {
      const row = make("div", null, "entry");
      row.append(
        make("time", e.time),
        make("code", e.type),
        make("span", message(e)),
        make("small", e.physical ? "G2" : e.type === "input" ? "Simulated" : "Local"),
      );
      return row;
    }),
  );
  if (!events.length)
    $("#rows").append(make("p", "Send a gesture or update a layer to see events here.", "fine"));
}
function renderStatus() {
  const m = state.mirror,
    active = m !== "off";
  $("#link").className = "status " + (m === "live" ? "live" : active ? "on" : "");
  $("#link span").textContent = {
    off: "Simulation only",
    live: "Live on G2",
    connecting: "Connecting…",
    stopping: "Releasing…",
  }[m];
  $("#mirror").disabled = m === "stopping";
  $("#mirror span").textContent = {
    off: "Mirror to G2",
    live: "Stop mirroring",
    connecting: "Cancel connection",
    stopping: "Releasing…",
  }[m];
  const last = state.last_write,
    change = state.change;
  $("#write").textContent = last
    ? last.bytes + " B · G2 ack " + last.ack_ms + " ms"
    : change
      ? (change.mode === "text" ? "Text update" : "Layout") + " · ~" + change.estimated_bytes + " B"
      : "No display writes";
  const d = state.device ?? {},
    yesNo = (v) => (v == null ? null : v ? "On" : "Off");
  const vals = [
    ["Battery", d.battery_percent == null ? null : d.battery_percent + "%"],
    ["Charge code", d.charging_code],
    ["Height", d.display_height == null ? null : d.display_height + " / 12"],
    ["Distance", d.display_distance == null ? null : d.display_distance + " / 2"],
    ["Brightness", d.brightness_level],
    ["Auto brightness", yesNo(d.auto_brightness)],
    ["Left firmware", d.left_firmware],
    ["Right firmware", d.right_firmware],
    ["Head-up", yesNo(d.head_up_enabled)],
    ["Head-up angle", d.head_up_angle],
    ["Wear detection", yesNo(d.wear_detection_enabled)],
    ["Silent mode", yesNo(d.silent_mode)],
  ];
  $("#snapshot").replaceChildren(
    ...vals.map(([k, v]) => {
      const row = make("div", null, "line");
      row.append(make("span", k), make("strong", v ?? "—"));
      return row;
    }),
  );
  updateSensor();
}
function updateSensor() {
  const m = state.motion,
    active = state.mirror !== "off";
  if (document.activeElement !== $("#pace")) $("#pace").value = String(m.interval_ms);
  for (const k of ["x", "y", "z"]) {
    const input = $("#axis-" + k);
    input.disabled = active;
    if (m.sample && document.activeElement !== input) input.value = m.sample[k];
    $("#val-" + k).textContent = m.sample ? m.sample[k].toFixed(3) : "—";
  }
  $("#sample").disabled = active;
  $("#motion-note").textContent = active
    ? "Motion reports arrive independently of lens updates."
    : "Move an axis to simulate a reading. A hardware interval applies when mirrored.";
  $("#rate").textContent = m.rate
    ? (active ? "G2" : "Simulated") +
      " · " +
      m.rate.count +
      (m.rate.count === 1 ? " sample" : " samples") +
      (m.rate.hz ? " · " + m.rate.hz.toFixed(1) + " Hz" : "")
    : m.interval_ms && active
      ? "Waiting for motion…"
      : "No samples";
}
function render(next) {
  const was = state;
  state = next;
  const changed = !was || JSON.stringify(next.page) !== JSON.stringify(was.page);
  if (changed) {
    drag = null;
    canvas.classList.remove("dragging");
    if (
      !was ||
      (current && !byId(current)) ||
      (!current && !dirty && (!was.page.layers.length || !next.page.layers.length))
    )
      edit(next.page.layers[0]?.id ?? null);
    else if (!dirty && current) edit(current);
    else {
      if (was.focus !== next.focus) {
        $("#capture").checked = !next.focus || next.focus === current;
        $("#capture").disabled = $("#capture").checked;
      }
      $("#cancel").hidden = !current && !next.page.layers.length;
      renderLayers();
      paint();
    }
  }
  if (!changed && JSON.stringify(was.selection) !== JSON.stringify(next.selection)) paint();
  if (
    !was ||
    next.mirror !== was.mirror ||
    next.change?.estimated_bytes !== was.change?.estimated_bytes ||
    next.last_write !== was.last_write ||
    next.device !== was.device ||
    changed
  )
    renderStatus();
  else updateSensor();
  if (!was || next.events[0]?.seq !== was.events[0]?.seq) renderEvents();
  if (next.mirror_error !== was?.mirror_error) fail(next.mirror_error ?? "");
}
let writes = Promise.resolve(),
  epoch = 0,
  disconnected = false;
function send(body, onError = fail) {
  epoch++;
  const run = async () => {
    try {
      const res = await fetch("/api", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const data = await res.json();
      if (!res.ok) throw Error(data.error);
      fail("");
      render(data);
      return true;
    } catch (e) {
      onError(e.message);
      return false;
    }
  };
  writes = writes.then(run, run);
  return writes;
}
async function poll() {
  try {
    await writes;
    const at = epoch;
    const url = state && !disconnected ? "/api/state?after=" + state.revision : "/api/state";
    const res = await fetch(url);
    if (!res.ok) throw Error();
    const data = await res.json();
    if (at === epoch && (!state || disconnected || data.revision !== state.revision)) {
      if (disconnected) fail("");
      disconnected = false;
      render(data);
    }
  } catch {
    disconnected = true;
    fail("Local connection lost. Start the simulator to reconnect.");
  }
  setTimeout(poll, disconnected ? 900 : 10);
}
$("#form").oninput = () => {
  dirty = true;
  lengthLabel();
};
$("#form").onsubmit = async (e) => {
  e.preventDefault();
  const layer = selection();
  const ok = await send({ action: "put", layer, focus: $("#capture").checked });
  if (ok) edit(layer.id);
};
for (const b of all("[data-kind]"))
  b.onclick = () => {
    if (kind === b.dataset.kind) return;
    const fresh = !current && !dirty;
    if (fresh) {
      edit(null, b.dataset.kind);
      return;
    }
    kind = b.dataset.kind;
    dirty = true;
    mark("[data-kind]", "kind", kind);
    $("#content").placeholder = kind === "text" ? "Enter text for the lenses" : "One item per line";
    $("#caption").textContent = kind === "text" ? "Content" : "Items · one per line";
    $("#apply").textContent = current ? "Apply changes" : "Add " + kind;
    lengthLabel();
  };
$("#new").onclick = () => {
  edit();
  $("#content").focus();
};
$("#cancel").onclick = () => edit(current ?? state.page.layers[0]?.id ?? null);
$("#remove").onclick = async () => {
  if (current && (await send({ action: "remove", id: current })))
    edit(state.page.layers.at(-1)?.id ?? null);
};
$("#clear").onclick = async () => {
  if (await send({ action: "clear" })) edit();
};
$("#mirror").onclick = () => send({ action: "mirror", enabled: state.mirror === "off" });
$("#clear-events").onclick = () => send({ action: "clear_events" });
$("#grid").onclick = () => {
  $("#grid").setAttribute("aria-pressed", String((showGuides = !showGuides)));
  paint();
};
$("#save").onclick = () => {
  paint(false);
  const a = make("a");
  a.href = canvas.toDataURL();
  a.download = "g2-preview.png";
  a.click();
  paint();
};
$("#expand").onclick = () =>
  document.fullscreenElement ? document.exitFullscreen() : canvas.requestFullscreen();
const xy = (e) => {
  const r = canvas.getBoundingClientRect();
  return {
    x: Math.round(((e.clientX - r.left) * 576) / r.width),
    y: Math.round(((e.clientY - r.top) * 288) / r.height),
  };
};
canvas.onpointerdown = (e) => {
  const p = xy(e);
  const layer = [...state.page.layers]
    .reverse()
    .find(({ rect: r }) => p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height);
  if (!layer) return;
  if (current !== layer.id || !dirty) edit(layer.id);
  drag = { id: layer.id, start: p, original: layer.rect, rect: { ...layer.rect } };
  canvas.setPointerCapture(e.pointerId);
  canvas.classList.add("dragging");
  paint();
};
canvas.onpointermove = (e) => {
  if (!drag) return;
  const p = xy(e),
    d = drag;
  for (const k of ["x", "y"]) {
    const max = k === "x" ? 576 - d.rect.width : 288 - d.rect.height;
    d.rect[k] = Math.min(max, Math.max(0, d.original[k] + p[k] - d.start[k]));
    $("#" + k).value = d.rect[k];
  }
  paint();
};
canvas.onpointerup = async () => {
  if (!drag) return;
  const d = drag;
  drag = null;
  canvas.classList.remove("dragging");
  if (d.original.x !== d.rect.x || d.original.y !== d.rect.y) {
    const layer = byId(d.id);
    if (layer) await send({ action: "put", layer: { ...layer, rect: d.rect } });
  }
  paint();
};
canvas.onpointercancel = () => {
  drag = null;
  canvas.classList.remove("dragging");
  if (current) edit(current);
  paint();
};
for (const b of all("[data-source]"))
  b.onclick = () => {
    source = b.dataset.source;
    mark("[data-source]", "source", source);
  };
for (const b of all("[data-input]"))
  b.onclick = () => send({ action: "gesture", source, kind: b.dataset.input });
for (const b of all("[data-tab]"))
  b.onclick = () => {
    mark("[data-tab]", "tab", b.dataset.tab);
    for (const e of all(".tab")) e.hidden = e.id !== b.dataset.tab;
  };
$("#pace").onchange = () => send({ action: "motion", interval_ms: Number($("#pace").value) });
let sampleTimer;
function sample() {
  clearTimeout(sampleTimer);
  send({
    action: "sample",
    ...Object.fromEntries(["x", "y", "z"].map((k) => [k, $("#axis-" + k).valueAsNumber])),
  });
}
for (const axis of ["x", "y", "z"]) {
  const row = make("label", null, "axis");
  const input = make("input");
  input.type = "range";
  input.min = -16;
  input.max = 16;
  input.step = 0.01;
  input.value = 0;
  input.id = "axis-" + axis;
  const val = make("output", "—");
  val.id = "val-" + axis;
  row.append(make("span", axis.toUpperCase()), input, val);
  $("#axes").append(row);
  input.oninput = () => {
    val.textContent = input.valueAsNumber.toFixed(3);
    clearTimeout(sampleTimer);
    sampleTimer = setTimeout(sample, 55);
  };
  input.onchange = sample;
}
$("#sample").onclick = sample;
const guide = $("#guide"),
  body = $("#guide-body");
function dialog(title) {
  $("#guide-title").textContent = title;
  body.replaceChildren();
  guide.showModal();
  guide.scrollTop = 0;
}
$("#close").onclick = () => guide.close();
guide.onclick = (e) => {
  const r = guide.getBoundingClientRect();
  if (
    e.target === guide &&
    (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)
  )
    guide.close();
};
$("#features").onclick = () => {
  dialog("G2 capabilities");
  body.append(
    make(
      "p",
      "Workbench controls run in the simulator. Bluetooth starts only when you choose Mirror to G2.",
    ),
  );
  for (const item of catalog.features) {
    const row = make("div", null, "info"),
      heading = make("div", null, "line");
    heading.append(make("h3", item.name), make("small", item.path));
    row.append(heading, make("p", item.detail));
    body.append(row);
  }
};
function example(title, command) {
  const group = make("article", null, "info"),
    head = make("div", null, "line");
  const copy = make("button", "Copy", "soft");
  copy.onclick = async () => {
    try {
      await navigator.clipboard.writeText(command);
      copy.textContent = "Copied";
      setTimeout(() => (copy.textContent = "Copy"), 1500);
    } catch {
      copy.textContent = "Select text below";
    }
  };
  head.append(make("h3", title), copy);
  group.append(head, make("pre", command));
  body.append(group);
}
function saveLayout(name, text) {
  const link = make("a");
  link.download = name;
  link.href = URL.createObjectURL(new Blob([text], { type: "application/json" }));
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
}
$("#layouts").onclick = () => {
  dialog("Import or export layout");
  const json = make("textarea", null, "json");
  json.value = JSON.stringify(state.page, null, 2);
  json.setAttribute("aria-label", "Layout JSON");
  json.spellcheck = false;
  json.rows = 10;
  const file = make("input");
  file.type = "file";
  file.hidden = true;
  file.accept = ".json,application/json";
  const error = make("small", null, "problem");
  error.setAttribute("role", "alert");
  error.hidden = true;
  const report = (message) => {
    error.textContent = message;
    error.hidden = !message;
  };
  const row = make("div", null, "group wrap-buttons");
  const open = make("button", "Open JSON", "soft"),
    save = make("button", "Save JSON", "soft"),
    apply = make("button", "Apply layout", "primary");
  open.onclick = () => file.click();
  file.onchange = async () => {
    const data = file.files[0];
    if (!data) return;
    try {
      if (data.size > 128 * 1024) throw Error("Use a G2 layout under 128 KiB.");
      json.value = JSON.stringify(JSON.parse(await data.text()), null, 2);
      report("");
    } catch (e) {
      report(e.message);
    }
    file.value = "";
  };
  save.onclick = () => {
    try {
      saveLayout("g2-layout.json", JSON.stringify(JSON.parse(json.value), null, 2));
      report("");
    } catch (e) {
      report(e.message);
    }
  };
  apply.onclick = async () => {
    try {
      const page = JSON.parse(json.value);
      if (await send({ action: "page", page }, report)) {
        edit(state.page.layers[0]?.id ?? null);
        guide.close();
      }
    } catch (e) {
      report(e.message);
    }
  };
  row.append(open, save, apply, file);
  body.append(
    make(
      "p",
      "Save the page or paste a layout here. Apply replaces all layers" +
        (state.mirror === "off" ? "." : " and updates the connected lenses."),
    ),
    json,
    error,
    row,
  );
  if (state.page.layers.length) {
    const group = make("div", null, "info");
    const sdk = make("button", "Export current page", "soft");
    sdk.onclick = async () => {
      try {
        const res = await fetch("/api/enterprise");
        const params = await res.json();
        if (!res.ok) throw Error(params.error);
        saveLayout("g2-enterprise-page.json", JSON.stringify(params, null, 2));
        report("");
      } catch (e) {
        report(e.message);
      }
    };
    group.append(
      make("h3", "Enterprise SDK"),
      make(
        "p",
        "Download createPage or rebuildPage parameters for a licensed mobile app. Uses the applied preview.",
      ),
      sdk,
    );
    body.append(group);
  }
};
$("#api").onclick = () => {
  dialog("Local API");
  const base = location.origin;
  body.append(
    make("p", "These commands use this session. Display writes also reach the lenses while mirroring."),
  );
  const post = (data) =>
    "curl -s " +
    base +
    "/api -H 'Content-Type: application/json' -d '" +
    JSON.stringify(data).replaceAll("'", "'\\''") +
    "'";
  const page = state.page.layers.length
    ? state.page
    : {
        layers: [
          { id: 1, rect: { x: 32, y: 88, width: 512, height: 64 }, body: { kind: "text", text: "Hello" } },
        ],
      };
  example(
    state.page.layers.length ? "Recreate this layout" : "Create a text layer",
    post({ action: "page", page }),
  );
  example(
    "Update a text layer",
    post({
      action: "text",
      id: state.page.layers.find((l) => l.body.kind === "text")?.id ?? firstFree(),
      text: "Updated",
    }),
  );
  example("Send a ring tap", post({ action: "gesture", source: "ring", kind: "tap" }));
  example("Read new events", "curl -s '" + base + "/api/events?after=" + state.revision + "'");
  example("Set motion interval", post({ action: "motion", interval_ms: 100 }));
  example("Inspect device and page state", "curl -s " + base + "/api/state");
  if (state.page.layers.length)
    example("Export Enterprise SDK page parameters", "curl -s " + base + "/api/enterprise");
};
async function start() {
  try {
    catalog = await (await fetch("/api/features")).json();
    for (const interval of catalog.motion.interval_ms.slice(1))
      $("#pace").add(new Option(interval + " ms", String(interval)));
    poll();
  } catch {
    fail("Could not load the G2 capability list. Refresh to reconnect.");
  }
}
start();
