// JanitorAI Zen control plane — vanilla JS, no build step, no framework.
// Everything is served from the loopback admin listener; the API is read-only
// except POST /api/doctor (guarded by a custom header + same-origin policy).
"use strict";

const $ = (sel) => document.querySelector(sel);
const apiToken = (() => {
  const url = new URL(location.href);
  const fromUrl = url.searchParams.get("token");
  if (fromUrl) { sessionStorage.setItem("zenAdminToken", fromUrl); return fromUrl; }
  return sessionStorage.getItem("zenAdminToken") || "";
})();

async function api(path, options = {}) {
  const headers = Object.assign({ "Accept": "application/json" }, options.headers || {});
  if (apiToken) headers["X-Zen-Admin-Token"] = apiToken;
  const response = await fetch(path, Object.assign({}, options, { headers }));
  if (response.status === 403) {
    const entered = prompt("Admin token required (ZEN_ADMIN_TOKEN):");
    if (entered) { sessionStorage.setItem("zenAdminToken", entered); location.reload(); }
    throw new Error("admin token required");
  }
  if (!response.ok) throw new Error("HTTP " + response.status);
  return response.json();
}

function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

function kv(parent, pairs) {
  parent.replaceChildren();
  for (const [k, v] of pairs) {
    parent.append(el("span", "", k), el("span", "", String(v)));
  }
}

function fmtDuration(sec) {
  sec = Math.max(0, Math.round(sec));
  const d = Math.floor(sec / 86400), h = Math.floor((sec % 86400) / 3600),
        m = Math.floor((sec % 3600) / 60), s = sec % 60;
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m ${s}s`;
  return `${s}s`;
}

function fmtBytes(n) {
  if (!n) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0, v = n;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v.toFixed(v >= 10 || i === 0 ? 0 : 1)} ${units[i]}`;
}

function statusClass(status) {
  if (status === null || status === undefined) return "";
  if (status < 400) return "status-ok";
  return "status-bad";
}

// ---------------------------------------------------------------- overview --
async function loadOverview() {
  const [state, store] = await Promise.all([api("/api/state"), api("/api/store")]);
  $("#version").textContent = "v" + state.v;
  $("#uptime").textContent = "up " + fmtDuration(state.uptime_s);
  if (state.admin.token_set) $("#gate").hidden = false;
  kv($("#ov-status"), [
    ["version", state.v], ["protocol", state.protocol],
    ["diagnostics", state.requests.ring_size + " entry ring"],
    ["model routing", state.flags.MODEL_ROUTING ? "ON (unsafe on gateways)" : "off"],
    ["error enrich", state.flags.ERROR_ENRICH ? "on" : "off"],
    ["image intake", state.flags.IMAGE_INTAKE ? "on" : "off"],
  ]);
  kv($("#ov-store"), [
    ["images", store.images], ["files", store.files],
    ["bytes", fmtBytes(store.bytes) + (store.quota_bytes ? " / " + fmtBytes(store.quota_bytes) : "")],
    ["dedupe", `${store.dedupe ? store.dedupe.hits : 0} hit(s), ${fmtBytes(store.dedupe ? store.dedupe.saved_bytes : 0)} saved`],
    ["dir", store.dir], ["store mode", state.store.open ? "open" : "token"],
  ]);
  kv($("#ov-requests"), [
    ["total", state.requests.total], ["errors", state.requests.errors],
    ["last", state.last ? `#${state.last.req_id} ${state.last.path}` : "none"],
  ]);
  const slots = $("#ov-slots");
  slots.replaceChildren();
  for (const slot of state.slots) {
    const chip = el("div", "chip");
    if (slot.last) chip.classList.add(slot.last.status >= 400 ? "down" : "up");
    chip.append(el("span", "state"));
    chip.append(document.createTextNode(slot.slot + " · " + slot.base));
    if (slot.last) {
      const st = el("div", "muted", `last: ${slot.last.status ?? "?"} ${slot.last.route_reason ?? ""}`);
      chip.append(st);
    }
    chip.title = JSON.stringify(slot, null, 2);
    slots.append(chip);
  }
  const warnings = $("#ov-warnings");
  warnings.replaceChildren();
  for (const warning of state.warnings) warnings.append(el("li", "", warning));
}

// ---------------------------------------------------------------- requests --
let requestRows = [];

function renderRequests(entries) {
  const tbody = $("#req-table tbody");
  tbody.replaceChildren();
  requestRows = entries.slice().reverse();
  for (const entry of requestRows) {
    const tr = el("tr");
    tr.append(
      el("td", "", (entry.ts || "").slice(11, 19)),
      el("td", "", entry.method),
      el("td", "path", entry.path),
      el("td", "", entry.slot ?? "—"),
      el("td", "", entry.route_reason ?? "—"),
      el("td", statusClass(entry.upstream_status), String(entry.upstream_status ?? "—")),
      el("td", "", entry.duration_ms ?? "—"),
      el("td", "", entry.req_id),
    );
    tr.addEventListener("click", () => showRequest(entry));
    tbody.append(tr);
  }
  if (!entries.length) {
    const tr = el("tr");
    const td = el("td", "muted", "no requests recorded yet");
    td.colSpan = 8;
    tr.append(td);
    tbody.append(tr);
  }
}

async function loadRequests() {
  const errors = $("#req-errors").checked ? "&errors=1" : "";
  const n = $("#req-n").value;
  const data = await api(`/api/requests?n=${n}${errors}`);
  renderRequests(data.entries);
}

function showRequest(entry) {
  const detail = $("#req-detail");
  detail.replaceChildren();
  detail.append(el("h3", "", "req " + entry.req_id));
  kv(detail, [
    ["time", entry.ts], ["method", entry.method], ["path", entry.path],
    ["slot", entry.slot ?? "—"], ["reason", entry.route_reason ?? "—"],
    ["model", entry.model || "—"], ["stream", String(entry.stream)],
    ["messages", String(entry.messages)], ["key fp", entry.key_fp],
    ["upstream url", entry.upstream_url ?? "—"],
    ["upstream status", String(entry.upstream_status ?? "—")],
    ["duration", (entry.duration_ms ?? "?") + " ms"],
    ["intake images", String(entry.intake_images)],
    ["retried", String(entry.retried)],
  ]);
  if (entry.hints && entry.hints.length) {
    detail.append(el("h3", "", "hints"));
    const ul = el("ul", "warnings");
    for (const hint of entry.hints) ul.append(el("li", "", hint));
    detail.append(ul);
  }
  if (entry.upstream_body) {
    detail.append(el("h3", "", "upstream body (redacted)"));
    detail.append(el("pre", "", entry.upstream_body));
  }
  detail.append(el("h3", "", "raw entry"));
  detail.append(el("pre", "", JSON.stringify(entry, null, 2)));
}

// ------------------------------------------------------------------ config --
async function loadConfig() {
  const cfg = await api("/api/config");
  const flags = $("#cfg-flags");
  flags.replaceChildren();
  for (const [k, v] of Object.entries(cfg.flags)) {
    const wrap = el("div");
    wrap.append(el("span", "muted", k + ": "), el("span", "", String(v)));
    flags.append(wrap);
  }
  const tbody = $("#cfg-routes tbody");
  tbody.replaceChildren();
  for (const [name, slot] of Object.entries(cfg.upstreams)) {
    const tr = el("tr");
    tr.append(
      el("td", "", name), el("td", "path", slot.base),
      el("td", "", (slot.paths || []).join(", ")),
      el("td", "", slot.session_header ? "yes" : "no"),
      el("td", "", slot.key_prefix ?? "—"),
      el("td", "", (slot.model_prefixes || []).join(", ") || "—"),
    );
    tbody.append(tr);
  }
  const warnings = $("#cfg-warnings");
  warnings.replaceChildren();
  for (const warning of cfg.warnings) warnings.append(el("li", "", warning));
}

// ------------------------------------------------------------------ doctor --
async function runDoctor() {
  const data = await api("/api/doctor", {
    method: "POST",
    headers: { "X-Zen-Admin": "1", "Content-Type": "application/json" },
    body: "{}",
  });
  renderDoctor(data);
}

function renderDoctor(data) {
  const summary = $("#doctor-summary");
  summary.replaceChildren();
  for (const [label, cls] of [
    ["total " + data.summary.total, ""],
    ["passed " + data.summary.passed, "ok"],
    ["failed " + data.summary.failed, data.summary.failed ? "bad" : "ok"],
  ]) {
    summary.append(el("span", "pill " + cls, label));
  }
  const tbody = $("#doctor-table tbody");
  tbody.replaceChildren();
  for (const check of data.checks) {
    const tr = el("tr");
    tr.append(
      el("td", "", check.name),
      el("td", check.ok ? "status-ok" : "status-bad", check.ok ? "pass" : "FAIL"),
      el("td", "", check.detail),
    );
    tbody.append(tr);
  }
}

async function loadDoctor() {
  const data = await api("/api/doctor");
  if (data.last) renderDoctor(data.last);
}

// ------------------------------------------------------------------- store --
async function loadStore() {
  const store = await api("/api/store");
  const used = store.bytes, quota = store.quota_bytes;
  const dedupe = store.dedupe || { hits: 0, saved_bytes: 0, indexed_blobs: 0 };
  kv($("#st-usage"), [
    ["images", store.images], ["files", store.files],
    ["used", fmtBytes(used)], ["quota", quota ? fmtBytes(quota) : "unlimited"],
    ["dedupe hits", dedupe.hits],
    ["bytes saved", fmtBytes(dedupe.saved_bytes)],
    ["indexed blobs", dedupe.indexed_blobs],
    ["dir", store.dir], ["public host", store.public_host || "(unset — relative URLs)"],
  ]);
  $("#st-bar").style.width = quota ? Math.min(100, (used / quota) * 100) + "%" : "0%";
  const gallery = $("#st-images");
  gallery.replaceChildren();
  for (const image of store.recent) {
    const fig = el("figure");
    const img = el("img");
    img.loading = "lazy";
    img.src = image.path;
    img.alt = image.name;
    fig.append(img, el("figcaption", "", image.name + " · " + fmtBytes(image.size)));
    gallery.append(fig);
  }
  if (!store.recent.length) gallery.append(el("p", "muted", "store is empty"));
}

// ---------------------------------------------------------------- plumbing --
const loaders = {
  overview: loadOverview,
  requests: loadRequests,
  config: loadConfig,
  doctor: loadDoctor,
  store: loadStore,
};

function activate(tab) {
  for (const button of document.querySelectorAll(".tab")) {
    button.classList.toggle("active", button.dataset.tab === tab);
  }
  for (const panel of document.querySelectorAll(".panel")) {
    panel.classList.toggle("active", panel.id === "tab-" + tab);
  }
  loaders[tab]?.().catch((error) => console.error(tab, error));
}

for (const button of document.querySelectorAll(".tab")) {
  button.addEventListener("click", () => activate(button.dataset.tab));
}
$("#refresh").addEventListener("click", () => {
  const active = document.querySelector(".tab.active");
  activate(active ? active.dataset.tab : "overview");
});
$("#req-errors").addEventListener("change", loadRequests);
$("#req-n").addEventListener("change", loadRequests);
$("#run-doctor").addEventListener("click", () => runDoctor().catch((e) => alert(e.message)));

activate("overview");
