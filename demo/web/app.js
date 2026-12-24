// personoid test console — dependency-free ES module client.
// The server API and WebSocket events are the contract; everything here is
// presentation and local UI state.

const $ = (selector, root = document) => root.querySelector(selector);

const PRESENCE_LABELS = {
  online: "online",
  idle: "idle",
  busy: "busy",
  asleep: "asleep",
};

const MOOD_LABELS = {
  enthusiastic: "enthusiastic",
  content: "content",
  agitated: "agitated",
  low: "low",
  restless: "restless",
  calm: "calm",
};

const state = {
  overview: null,
  detail: null,
  memory: null,
  messages: [],
  selectedHuman: null,
  selectedPeer: null,
  inspectorTab: "profile",
  includeArchived: false,
  typing: false,
  sending: false,
  ws: null,
  wsOpen: false,
  everConnected: false,
  clock: { now: 0, scale: 1, paused: false, receivedAt: performance.now() },
  conversationToken: 0,
  detailTimer: null,
  memoryTimer: null,
};

// ---------------------------------------------------------------- utilities

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = text;
  return node;
}

function clear(node) {
  node.replaceChildren();
}

function hueFor(text) {
  let hash = 0;
  for (let i = 0; i < text.length; i++) {
    hash = (hash * 31 + text.charCodeAt(i)) >>> 0;
  }
  return hash % 360;
}

function avatarFor(person, { small = false, presence = true } = {}) {
  const node = el("div", `avatar${small ? " small" : ""}`);
  node.style.setProperty("--hue", hueFor(person.id || person.name || "?"));
  node.textContent = (person.name || "?").trim().charAt(0).toUpperCase();
  if (presence && person.presence) {
    const dot = el("span", `presence-dot ${person.presence}`);
    dot.title = PRESENCE_LABELS[person.presence] || person.presence;
    node.append(dot);
  }
  return node;
}

async function api(path, options = {}) {
  const init = { ...options, headers: { ...(options.headers || {}) } };
  if (init.body !== undefined) {
    init.headers["content-type"] = "application/json";
  }
  const response = await fetch(path, init);
  let data = null;
  try {
    data = await response.json();
  } catch {
    data = null;
  }
  if (!response.ok) {
    const message = (data && data.error) || `Error ${response.status}`;
    throw new Error(message);
  }
  return data;
}

function toast(message, kind = "info", ms = 4200) {
  const box = $("#toasts");
  const node = el("div", `toast ${kind}`, message);
  box.append(node);
  setTimeout(() => node.remove(), ms);
}

function showComposerError(message) {
  const node = $("#composer-error");
  if (!message) {
    node.classList.add("hidden");
    node.textContent = "";
    return;
  }
  node.textContent = message;
  node.classList.remove("hidden");
}

// -------------------------------------------------------------------- clock

function setClock(clock) {
  state.clock = {
    now: clock.now,
    scale: clock.scale,
    paused: clock.paused,
    receivedAt: performance.now(),
  };
  syncClockControls();
  updateClockText();
}

function simNow() {
  const c = state.clock;
  if (c.paused) return c.now;
  return c.now + (performance.now() - c.receivedAt) * c.scale;
}

function humanOffset() {
  if (state.detail && state.detail.utc_offset_minutes !== undefined) {
    return state.detail.utc_offset_minutes;
  }
  return 60;
}

function localIso(ts, offsetMinutes) {
  return new Date(ts + offsetMinutes * 60000).toISOString();
}

function formatLocalTime(ts, offsetMinutes) {
  return localIso(ts, offsetMinutes).slice(11, 16);
}

function formatLocalDateTime(ts, offsetMinutes) {
  const iso = localIso(ts, offsetMinutes);
  return `${iso.slice(8, 10)}/${iso.slice(5, 7)} ${iso.slice(11, 16)}`;
}

function formatLocalDay(ts, offsetMinutes) {
  const date = new Date(ts + offsetMinutes * 60000);
  return date.toLocaleDateString("en-US", {
    weekday: "short",
    day: "numeric",
    month: "short",
    timeZone: "UTC",
  });
}

function updateClockText() {
  const now = simNow();
  const offset = humanOffset();
  $("#clock-time").textContent = formatLocalTime(now, offset);
  $("#clock-date").textContent = formatLocalDay(now, offset);
  state.clock.paused
    ? $("#clock-dot").classList.add("paused")
    : $("#clock-dot").classList.remove("paused");
  const headerClock = $("#header-clock");
  if (headerClock) headerClock.textContent = formatLocalTime(now, offset);
}

function syncClockControls() {
  const pauseBtn = $("#btn-pause");
  if (pauseBtn) pauseBtn.textContent = state.clock.paused ? "▶" : "⏸";
  const select = $("#scale-select");
  if (select) {
    const value = String(state.clock.scale);
    if ([...select.options].some((o) => o.value === value)) select.value = value;
  }
}

function bindTimeControls() {
  $("#btn-pause").addEventListener("click", () => {
    postTime({ paused: !state.clock.paused });
  });
  $("#scale-select").addEventListener("change", (event) => {
    postTime({ scale: Number(event.target.value) });
  });
  $("#btn-advance-hour").addEventListener("click", () => {
    postTime({ advance_ms: 3600000 });
  });
  $("#btn-advance-day").addEventListener("click", () => {
    postTime({ advance_ms: 86400000 });
  });
}

async function postTime(body) {
  try {
    const result = await api("/api/time", {
      method: "POST",
      body: JSON.stringify(body),
    });
    setClock(result.clock);
    await refreshOverview();
    if (state.selectedHuman) {
      await loadDetail();
      if (state.inspectorTab === "memory") await loadMemory();
      else scheduleMemoryRefresh(600);
    }
    if (body.advance_ms) {
      toast("Time advanced — life, mood and consolidation updated.", "info", 3000);
    }
  } catch (error) {
    toast(error.message, "error");
  }
}

// ------------------------------------------------------------------- rails

function selectedCard() {
  if (!state.overview) return null;
  const card = state.overview.humans.find((h) => h.id === state.selectedHuman);
  if (!card) return null;
  if (state.detail && state.detail.id === card.id) {
    return {
      ...card,
      presence: state.detail.life.presence,
      activity: state.detail.life.activity,
      energy: state.detail.life.energy,
      mood: state.detail.mood,
      mood_label: state.detail.mood_label,
    };
  }
  return card;
}

function selectedPeer() {
  if (!state.overview) return { id: state.selectedPeer || "alex", name: "Alex" };
  const peer = state.overview.peers.find((p) => p.id === state.selectedPeer);
  return peer || { id: state.selectedPeer || "alex", name: "Alex" };
}

function renderRails() {
  const humanList = $("#human-list");
  clear(humanList);
  const humans = state.overview ? state.overview.humans : [];
  if (!humans.length) {
    humanList.append(el("div", "muted", "No humans. Run `personoid init`."));
  }
  for (const human of humans) {
    const item = el(
      "button",
      `human-item${human.id === state.selectedHuman ? " active" : ""}`
    );
    item.type = "button";
    item.append(avatarFor(human));
    const meta = el("div", "human-meta");
    meta.append(el("span", "human-name", human.name));
    meta.append(el("span", "human-activity", human.activity ? human.activity.label : ""));
    item.append(meta);
    item.addEventListener("click", () => selectHuman(human.id));
    humanList.append(item);
  }

  const peerList = $("#peer-list");
  clear(peerList);
  for (const peer of state.overview ? state.overview.peers : []) {
    const chip = el(
      "button",
      `peer-chip${peer.id === state.selectedPeer ? " active" : ""}`,
      peer.name
    );
    chip.type = "button";
    chip.addEventListener("click", () => selectPeer(peer.id));
    peerList.append(chip);
  }
  renderProvider();
}

function renderProvider() {
  const box = $("#provider-info");
  if (!box || !state.overview) return;
  clear(box);
  const chatRow = el("div", "provider-row");
  chatRow.append(el("span", null, "chat"), el("b", null, state.overview.chat_provider || "mock"));
  const utilityRow = el("div", "provider-row");
  utilityRow.append(
    el("span", null, "utility"),
    el("b", null, state.overview.utility_provider || "disabled")
  );
  const embedRow = el("div", "provider-row");
  embedRow.append(
    el("span", null, "embedding"),
    el("b", null, state.overview.embedding_provider || "lexical only")
  );
  const wsRow = el("div", "ws-state");
  wsRow.append(
    el("span", `ws-dot${state.wsOpen ? " ok" : ""}`),
    el("span", null, state.wsOpen ? "live event stream connected" : "reconnecting…")
  );
  box.append(chatRow, utilityRow, embedRow, wsRow);
}

function renderHeader() {
  const header = $("#chat-header");
  clear(header);
  const card = selectedCard();
  if (!card) {
    header.append(el("div", "head-name", "personoid"));
    return;
  }
  header.append(avatarFor(card));
  const meta = el("div", "head-meta");
  meta.append(el("div", "head-name", card.name));
  const presence = PRESENCE_LABELS[card.presence] || card.presence;
  const activity = card.activity ? card.activity.label : "";
  const status = el(
    "div",
    "head-status",
    `${presence} · ${activity} · ${MOOD_LABELS[card.mood_label] || card.mood_label}`
  );
  meta.append(status);
  header.append(meta);
  const clock = el("div", "local-clock", formatLocalTime(simNow(), humanOffset()));
  clock.id = "header-clock";
  header.append(clock);
  header.append(
    el("div", "mood-chip", MOOD_LABELS[card.mood_label] || card.mood_label || "")
  );
}

function renderNow() {
  const panel = $("#now-panel");
  clear(panel);
  const card = selectedCard();
  if (!card) {
    panel.append(el("div", "muted", "Pick a human."));
    return;
  }
  const title = el("div", "now-title");
  title.append(el("span", null, "Right now"));
  title.append(el("span", "mood-chip", MOOD_LABELS[card.mood_label] || card.mood_label));
  panel.append(title);
  panel.append(
    el(
      "div",
      "now-activity",
      `${PRESENCE_LABELS[card.presence] || card.presence} · ${card.activity.label}`
    )
  );

  const meter = (label, kind, value, min, max) => {
    const row = el("div", "meter-row");
    row.append(el("span", null, label));
    const track = el("div", `meter ${kind}`);
    const fill = el("span");
    const pct = Math.max(0, Math.min(1, (value - min) / (max - min))) * 100;
    fill.style.width = `${pct.toFixed(0)}%`;
    track.append(fill);
    row.append(track);
    row.append(el("span", "meter-value", value.toFixed(2)));
    return row;
  };
  panel.append(meter("Pleasure", "pleasure", card.mood.pleasure, -1, 1));
  panel.append(meter("Arousal", "arousal", card.mood.arousal, -1, 1));
  panel.append(meter("Dominance", "dominance", card.mood.dominance, -1, 1));
  panel.append(meter("Energy", "energy", card.energy, 0, 1));

  const actions = el("div", "now-actions");
  const consolidateBtn = el("button", "action-btn accent", "Consolidate memory");
  consolidateBtn.type = "button";
  consolidateBtn.addEventListener("click", consolidate);
  actions.append(consolidateBtn);
  panel.append(actions);
}

function renderTyping() {
  const node = $("#typing");
  const card = selectedCard();
  if (!state.typing || !card) {
    node.classList.add("hidden");
    return;
  }
  node.classList.remove("hidden");
  $(".typing-name", node).textContent = `${card.name} is typing`;
}

// --------------------------------------------------------------- messages

function renderMessages() {
  const box = $("#messages");
  clear(box);
  const card = selectedCard();
  const peer = selectedPeer();
  if (!card) return;
  if (!state.messages.length) {
    const empty = el("div", "empty-state");
    empty.append(el("strong", null, `Say something to ${card.name}`));
    empty.append(
      el(
        "span",
        null,
        "Messages arrive at a human pace: typing indicator, replies split into several parts, realistic delays."
      )
    );
    box.append(empty);
    return;
  }
  const offset = humanOffset();
  let previousRole = null;
  for (const message of state.messages) {
    const isHuman = message.role === "assistant";
    const continuation = previousRole === message.role;
    const row = el("div", `msg ${isHuman ? "human" : "user"}${continuation ? " cont" : ""}`);
    if (isHuman) {
      row.append(continuation ? el("div", "avatar") : avatarFor(card));
    } else {
      row.append(continuation ? el("div", "avatar") : avatarFor(peer, { presence: false }));
    }
    const body = el("div", "msg-body");
    if (!continuation) {
      body.append(el("div", "msg-author", isHuman ? card.name : peer.name));
    }
    body.append(el("div", "bubble", message.content));
    if (!continuation && message.ts) {
      body.append(el("div", "msg-time", formatLocalTime(message.ts, offset)));
    }
    row.append(body);
    box.append(row);
    previousRole = message.role;
  }
  box.scrollTop = box.scrollHeight;
}

function appendMessage(role, content, ts) {
  state.messages.push({ role, content, ts: ts || simNow() });
  renderMessages();
}

function bindComposer() {
  const form = $("#composer");
  const input = $("#composer-input");
  const submit = $("#send-btn");

  const updateHeight = () => {
    input.style.height = "auto";
    input.style.height = `${Math.min(input.scrollHeight, 140)}px`;
  };
  input.addEventListener("input", updateHeight);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      form.requestSubmit();
    }
  });

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const text = input.value.trim();
    if (!text || state.sending || !state.selectedHuman) return;
    input.value = "";
    updateHeight();
    await sendMessage(text);
  });

  state.setSendingUI = (sending) => {
    input.disabled = sending;
    submit.disabled = sending;
    if (!sending) input.focus();
  };
  state.setSendingUI(false);
}

async function sendMessage(text) {
  const human = state.selectedHuman;
  const peer = state.selectedPeer;
  if (!human || !peer) return;
  state.sending = true;
  showComposerError("");
  // Fallback when the WebSocket is down: render locally so the user still
  // sees their own message; the reply is loaded when the POST resolves.
  if (!state.wsOpen) appendMessage("user", text, simNow());
  state.setSendingUI(true);
  try {
    await api(`/api/humans/${human}/conversation/${peer}/messages`, {
      method: "POST",
      body: JSON.stringify({ text }),
    });
    if (!state.wsOpen) {
      await loadConversation();
    }
    scheduleDetailRefresh();
    scheduleMemoryRefresh();
  } catch (error) {
    state.typing = false;
    renderTyping();
    showComposerError(error.message);
    toast(error.message, "error");
    if (!state.wsOpen) await loadConversation();
  } finally {
    state.sending = false;
    state.setSendingUI(false);
    inputFocus();
  }
}

function inputFocus() {
  const input = $("#composer-input");
  if (input && !input.disabled) input.focus();
}

// ---------------------------------------------------------------- inspector

function bindTabs() {
  for (const button of document.querySelectorAll("#tabs .tab")) {
    button.addEventListener("click", () => {
      state.inspectorTab = button.dataset.tab;
      renderInspector();
      if (state.inspectorTab === "memory") loadMemory();
    });
  }
}

function renderInspector() {
  for (const button of document.querySelectorAll("#tabs .tab")) {
    button.classList.toggle("active", button.dataset.tab === state.inspectorTab);
  }
  const body = $("#inspector-body");
  clear(body);
  if (!state.detail) {
    body.append(el("div", "muted", "Loading…"));
    return;
  }
  if (state.inspectorTab === "profile") renderProfile(body);
  else if (state.inspectorTab === "memory") renderMemoryPanel(body);
  else renderUsagePanel(body);
}

function section(title, children) {
  const wrap = el("section");
  wrap.append(el("div", "section-title", title));
  for (const child of children) wrap.append(child);
  return wrap;
}

function renderProfile(container) {
  const detail = state.detail;
  container.append(section("About", [el("p", "bio", detail.bio || "—")]));

  if (detail.values && detail.values.length) {
    const chips = el("div", "chips");
    for (const value of detail.values) chips.append(el("span", "chip", value));
    container.append(section("Values", [chips]));
  }
  if (detail.interests && detail.interests.length) {
    const chips = el("div", "chips");
    for (const interest of detail.interests) chips.append(el("span", "chip", interest));
    container.append(section("Interests", [chips]));
  }

  const grid = el("div", "stat-grid");
  const stat = (value, label) => {
    const box = el("div", "stat");
    box.append(el("b", null, String(value)));
    box.append(el("span", null, label));
    return box;
  };
  grid.append(
    stat(detail.stats.episodes, "active memories"),
    stat(detail.stats.facts, "facts"),
    stat(detail.stats.relationships, "relations"),
    stat(detail.stats.messages, "messages"),
    stat(detail.stats.vectors ?? 0, "embeddings"),
    stat(detail.stats.archived, "archived")
  );
  container.append(section("Memory at a glance", [grid]));

  const kv = el("dl", "kv");
  const add = (key, value) => {
    kv.append(el("dt", null, key));
    kv.append(el("dd", null, String(value)));
  };
  add("Age", detail.age ?? "—");
  add("Pronouns", detail.pronouns || "—");
  add("Timezone", `UTC${detail.utc_offset_minutes >= 0 ? "+" : ""}${detail.utc_offset_minutes / 60}h`);
  const timezone = detail.utc_offset_minutes;
  if (timezone !== undefined) {
    add("Simulated day", String(Math.floor((simNow() + timezone * 60000) / 86400000)));
  }
  container.append(section("Basics", [kv]));
}

function renderMemoryPanel(container) {
  if (!state.memory) {
    container.append(el("div", "muted", "Loading memory…"));
    return;
  }
  const memory = state.memory;
  const toolbar = el("div", "mem-toolbar");
  toolbar.append(
    el(
      "span",
      null,
      `${memory.stats.episodes} active · ${memory.stats.archived} archived · ${memory.stats.facts} facts · ${memory.stats.vectors ?? 0} vectors`
    )
  );
  const label = el("label");
  const checkbox = document.createElement("input");
  checkbox.type = "checkbox";
  checkbox.checked = state.includeArchived;
  checkbox.addEventListener("change", () => {
    state.includeArchived = checkbox.checked;
    loadMemory();
  });
  label.append(checkbox, el("span", null, "archived"));
  toolbar.append(label);
  container.append(toolbar);

  const offset = humanOffset();
  const episodes = [...memory.episodes].sort((a, b) => b.occurred_at - a.occurred_at);
  const episodeNodes = [];
  for (const item of episodes) {
    if (item.archived && !state.includeArchived) continue;
    const node = el("div", `mem-item${item.archived ? " archived" : ""}`);
    node.append(el("div", "mem-content", item.content));
    const meta = el("div", "mem-meta");
    meta.append(
      el(
        "span",
        null,
        `${formatLocalDateTime(item.occurred_at, offset)} · ${item.kind}${item.archived ? " · archived" : ""}`
      )
    );
    meta.append(el("span", null, `strength ${Math.round(item.strength * 100)}%`));
    node.append(meta);
    const bar = el(
      "div",
      `strength${item.strength < 0.25 ? " low" : item.strength < 0.55 ? " mid" : ""}`
    );
    const fill = el("span");
    fill.style.width = `${Math.max(2, Math.min(100, item.strength * 100))}%`;
    bar.append(fill);
    node.append(bar);
    episodeNodes.push(node);
  }
  container.append(
    section("Episodic memories", episodeNodes.length ? episodeNodes : [el("div", "muted", "No memories yet.")])
  );

  const factNodes = memory.facts.map((fact) => {
    const node = el("div", "fact");
    node.append(el("span", null, fact.content));
    node.append(el("small", null, `${fact.category} · importance ${fact.importance.toFixed(2)}`));
    return node;
  });
  container.append(
    section("Semantic facts", factNodes.length ? factNodes : [el("div", "muted", "No facts promoted yet (configure a utility model for nightly promotion).")])
  );

  const relationNodes = memory.relationships.map((rel) => {
    const card = el("div", "rel-card");
    const head = el("div", "rel-head");
    head.append(el("strong", null, rel.display_name), el("span", null, `${rel.interactions} interactions`));
    card.append(head);
    const meta = el("div", "mem-meta");
    meta.append(el("span", null, `sentiment ${rel.sentiment >= 0 ? "+" : ""}${rel.sentiment.toFixed(2)}`));
    meta.append(el("span", null, `familiarity ${Math.round(rel.familiarity * 100)}%`));
    card.append(meta);
    if (rel.facts && rel.facts.length) {
      const list = el("ul", "rel-facts");
      for (const fact of rel.facts) list.append(el("li", null, fact.content));
      card.append(list);
    }
    return card;
  });
  container.append(
    section("Relationships", relationNodes.length ? relationNodes : [el("div", "muted", "No relationships yet.")])
  );
}

function renderUsagePanel(container) {
  const detail = state.detail;
  const usage = detail.usage || {};
  const kv = el("dl", "kv");
  const add = (key, value) => {
    kv.append(el("dt", null, key));
    kv.append(el("dd", null, String(value)));
  };
  add("Conversation turns", usage.turns ?? 0);
  add("LLM calls (chat)", (usage.llm_calls ?? 0) - (usage.utility_calls ?? 0));
  add("LLM calls (utility)", usage.utility_calls ?? 0);
  add("Prompt tokens", usage.prompt_tokens ?? 0);
  add("Completion tokens", usage.completion_tokens ?? 0);
  add(
    "Total tokens",
    (usage.prompt_tokens ?? 0) + (usage.completion_tokens ?? 0)
  );
  add(
    "Last consolidation",
    detail.last_consolidated_day === null || detail.last_consolidated_day === undefined
      ? "never"
      : `day #${detail.last_consolidated_day}`
  );
  container.append(section("Counters", [kv]));

  const budgets = el("div", "muted");
  budgets.textContent =
    "The runtime only calls the LLM on a conversation turn and for nightly promotion. Life, mood, memory and reply pacing are deterministic.";
  container.append(section("Principle", [budgets]));
}

async function consolidate() {
  if (!state.selectedHuman) return;
  try {
    const summary = await api(`/api/humans/${state.selectedHuman}/consolidate`, {
      method: "POST",
    });
    const parts = [];
    parts.push(`${summary.archived + summary.duplicates_archived} archived`);
    parts.push(`${summary.promoted_facts} fact(s) promoted`);
    if (summary.embeddings_added) parts.push(`${summary.embeddings_added} embedding(s)`);
    if (summary.warning) parts.push(`warning: ${summary.warning}`);
    toast(`Consolidation: ${parts.join(", ")}.`, summary.warning ? "error" : "success", 5000);
    await loadDetail();
    if (state.inspectorTab === "memory") await loadMemory();
    else loadMemory();
  } catch (error) {
    toast(error.message, "error");
  }
}

// ------------------------------------------------------------------ loading

async function refreshOverview() {
  const data = await api("/api/overview");
  state.overview = data;
  setClock(data.clock);
  if (!state.selectedHuman && data.humans.length) {
    state.selectedHuman = data.humans[0].id;
  }
  if (!state.selectedPeer) {
    state.selectedPeer = data.peers.length ? data.peers[0].id : "alex";
  }
  renderRails();
  renderHeader();
  renderNow();
  renderTyping();
}

async function loadConversation() {
  if (!state.selectedHuman || !state.selectedPeer) return;
  const token = ++state.conversationToken;
  const human = state.selectedHuman;
  const peer = state.selectedPeer;
  try {
    const data = await api(`/api/humans/${human}/conversation/${peer}`);
    if (token !== state.conversationToken) return;
    state.messages = data.messages.map((m) => ({
      role: m.role,
      content: m.content,
      ts: m.ts,
    }));
    renderMessages();
  } catch (error) {
    if (token === state.conversationToken) toast(error.message, "error");
  }
}

async function loadDetail() {
  if (!state.selectedHuman) return;
  const human = state.selectedHuman;
  try {
    const data = await api(`/api/humans/${human}`);
    if (state.selectedHuman !== human) return;
    state.detail = data;
    const card = state.overview?.humans.find((h) => h.id === human);
    if (card) {
      card.presence = data.life.presence;
      card.activity = data.life.activity;
      card.energy = data.life.energy;
      card.mood = data.mood;
      card.mood_label = data.mood_label;
      renderRails();
    }
    renderHeader();
    renderNow();
    renderInspector();
  } catch (error) {
    toast(error.message, "error");
  }
}

async function loadMemory() {
  if (!state.selectedHuman) return;
  const human = state.selectedHuman;
  try {
    const query = state.includeArchived ? "?include_archived=true" : "";
    const data = await api(`/api/humans/${human}/memory${query}`);
    if (state.selectedHuman !== human) return;
    state.memory = data;
    if (state.inspectorTab === "memory") renderInspector();
  } catch (error) {
    toast(error.message, "error");
  }
}

function scheduleDetailRefresh() {
  clearTimeout(state.detailTimer);
  state.detailTimer = setTimeout(() => {
    loadDetail();
  }, 350);
}

function scheduleMemoryRefresh(delay = 450) {
  if (state.inspectorTab !== "memory") return;
  clearTimeout(state.memoryTimer);
  state.memoryTimer = setTimeout(() => {
    loadMemory();
  }, delay);
}

async function selectHuman(id) {
  if (!id) return;
  state.selectedHuman = id;
  state.detail = null;
  state.memory = null;
  state.messages = [];
  state.typing = false;
  state.inspectorTab = "profile";
  renderRails();
  renderHeader();
  renderNow();
  renderTyping();
  renderInspector();
  await Promise.all([loadConversation(), loadDetail()]);
  if (state.selectedHuman === id) {
    loadMemory();
    inputFocus();
  }
}

async function selectPeer(peerId) {
  if (!peerId || peerId === state.selectedPeer) return;
  state.selectedPeer = peerId;
  state.messages = [];
  state.typing = false;
  renderRails();
  renderHeader();
  renderMessages();
  renderTyping();
  await loadConversation();
  inputFocus();
}

// ---------------------------------------------------------------- WebSocket

function connectEvents() {
  const protocol = location.protocol === "https:" ? "wss" : "ws";
  const ws = new WebSocket(`${protocol}://${location.host}/api/events`);
  state.ws = ws;
  ws.addEventListener("open", () => {
    state.wsOpen = true;
    if (state.everConnected) {
      // Catch up on anything missed while disconnected.
      refreshOverview()
        .then(() => {
          if (state.selectedHuman) {
            loadDetail();
            loadConversation();
            loadMemory();
          }
        })
        .catch(() => {});
    }
    state.everConnected = true;
    renderProvider();
  });
  ws.addEventListener("message", (event) => {
    let payload;
    try {
      payload = JSON.parse(event.data);
    } catch {
      return;
    }
    handleEvent(payload);
  });
  ws.addEventListener("close", () => {
    state.wsOpen = false;
    renderProvider();
    setTimeout(connectEvents, 1500);
  });
  ws.addEventListener("error", () => {
    // `close` follows and schedules the reconnect.
  });
}

function matchesSelection(event) {
  return event.human === state.selectedHuman && event.peer === state.selectedPeer;
}

function handleEvent(event) {
  switch (event.type) {
    case "hello":
    case "clock":
      setClock({ now: event.now, scale: event.scale, paused: event.paused });
      break;
    case "typing":
      if (matchesSelection(event)) {
        state.typing = event.state === "start";
        renderTyping();
      }
      break;
    case "message":
      if (matchesSelection(event)) {
        appendMessage(event.role, event.text, event.ts);
        scheduleDetailRefresh();
        scheduleMemoryRefresh(800);
      }
      break;
    case "life": {
      const card = state.overview?.humans.find((h) => h.id === event.human);
      if (card) {
        card.presence = event.presence;
        card.activity = event.activity;
        card.energy = event.energy;
        renderRails();
      }
      if (event.human === state.selectedHuman && state.detail) {
        state.detail.life = event.presence
          ? {
              activity: event.activity,
              energy: event.energy,
              presence: event.presence,
              updated_at: state.detail.life ? state.detail.life.updated_at : simNow(),
            }
          : state.detail.life;
        renderHeader();
        renderNow();
      }
      break;
    }
    case "mood": {
      const card = state.overview?.humans.find((h) => h.id === event.human);
      if (card) card.mood_label = event.label;
      if (event.human === state.selectedHuman && state.detail) {
        state.detail.mood = event.mood;
        state.detail.mood_label = event.label;
        renderHeader();
        renderNow();
      }
      if (card) card.mood = event.mood;
      renderRails();
      break;
    }
    case "memory":
      if (event.human === state.selectedHuman) {
        scheduleDetailRefresh();
        scheduleMemoryRefresh();
      }
      break;
    case "error":
      toast(`${event.human} : ${event.message}`, "error");
      break;
    default:
      break;
  }
}

// --------------------------------------------------------------------- boot

async function boot() {
  bindTimeControls();
  bindTabs();
  bindComposer();
  setInterval(updateClockText, 250);

  try {
    await refreshOverview();
  } catch (error) {
    toast(error.message, "error");
    return;
  }

  if (!state.overview.humans.length) {
    renderHeader();
    renderNow();
    renderMessages();
    renderInspector();
    return;
  }
  const first = state.overview.humans[0].id;
  state.selectedHuman = null;
  await selectHuman(first);
  connectEvents();
}

boot();
