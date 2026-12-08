const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const systemTheme = window.matchMedia("(prefers-color-scheme: light)");
const themeToggle = document.querySelector(".theme-toggle");
let explicitTheme = false;
try {
  explicitTheme = ["light", "dark"].includes(localStorage.getItem("portfolio-theme"));
} catch {
  // Storage can be blocked; the theme still works for this page view.
}

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  if (!themeToggle) return;
  const isLight = theme === "light";
  themeToggle.setAttribute("aria-pressed", String(isLight));
  themeToggle.setAttribute("aria-label", `Switch to ${isLight ? "dark" : "light"} mode`);
  themeToggle.querySelector(".theme-label").textContent = `${isLight ? "Dark" : "Light"} mode`;
  themeToggle.querySelector(".theme-icon").textContent = isLight ? "☾" : "☼";
}
setTheme(document.documentElement.dataset.theme || (systemTheme.matches ? "light" : "dark"));
themeToggle?.addEventListener("click", () => {
  explicitTheme = true;
  setTheme(document.documentElement.dataset.theme === "light" ? "dark" : "light");
  try { localStorage.setItem("portfolio-theme", document.documentElement.dataset.theme); } catch { /* Optional persistence. */ }
});
systemTheme.addEventListener("change", () => {
  if (!explicitTheme) setTheme(systemTheme.matches ? "light" : "dark");
});

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

// Pause dismissal while someone reads or operates the notification.
function toast(message, kind = "success") {
  const region = document.querySelector(".toast-region");
  const node = element("div", "toast");
  node.dataset.kind = kind;
  node.setAttribute("role", "status");
  node.setAttribute("aria-atomic", "true");
  const content = element("div", "toast-content");
  const title = element("strong", "toast-title", kind === "error" ? "Please try again" : "Message sent");
  const description = element("p", "toast-message");
  const close = element("button", "toast-dismiss", "×");
  close.type = "button";
  close.setAttribute("aria-label", "Dismiss notification");
  content.append(title, description);
  node.append(content, close);
  region.append(node);
  requestAnimationFrame(() => { description.textContent = message; });
  let timer;
  const pause = () => clearTimeout(timer);
  const resume = () => {
    pause();
    if (!node.matches(":hover, :focus-within")) timer = setTimeout(() => node.remove(), 8000);
  };
  node.addEventListener("mouseenter", pause);
  node.addEventListener("mouseleave", resume);
  node.addEventListener("focusin", pause);
  node.addEventListener("focusout", resume);
  close.addEventListener("click", () => {
    pause();
    if (document.activeElement === close) {
      (document.querySelector(".submit-button") || themeToggle)?.focus();
    }
    node.remove();
  });
  resume();
}

// Reveals never hide content from browsers without IntersectionObserver or from reduced-motion users.
const revealItems = document.querySelectorAll(".reveal");
document.querySelectorAll(".project-card").forEach((card, index) => card.style.setProperty("--i", index));
document.querySelectorAll(".hero-word").forEach((word, index) => word.style.setProperty("--i", index));
if ("IntersectionObserver" in window && !reducedMotion.matches) {
  document.documentElement.classList.add("reveal-ready");
  const observer = new IntersectionObserver((entries) => {
    entries.forEach((entry) => {
      if (entry.isIntersecting) {
        entry.target.classList.add("is-visible");
        observer.unobserve(entry.target);
      }
    });
  }, { threshold: 0.12 });
  revealItems.forEach((item) => observer.observe(item));
}
reducedMotion.addEventListener("change", () => {
  if (reducedMotion.matches) {
    document.documentElement.classList.remove("reveal-ready");
    document.querySelectorAll(".project-card").forEach((card) => {
      card.style.removeProperty("--tilt-x");
      card.style.removeProperty("--tilt-y");
    });
  }
});

// Rotate only the illustration, preserving the card's reveal transform and focus target.
const finePointer = window.matchMedia("(hover: hover) and (pointer: fine)");
document.querySelectorAll(".project-card").forEach((card) => {
  let frame = 0;
  card.addEventListener("pointermove", (event) => {
    cancelAnimationFrame(frame);
    if (reducedMotion.matches || !finePointer.matches || event.pointerType === "touch") return;
    frame = requestAnimationFrame(() => {
      const rect = card.getBoundingClientRect();
      card.style.setProperty("--tilt-x", `${((event.clientY - rect.top) / rect.height - 0.5) * -6}deg`);
      card.style.setProperty("--tilt-y", `${((event.clientX - rect.left) / rect.width - 0.5) * 6}deg`);
    });
  });
  card.addEventListener("pointerleave", () => {
    cancelAnimationFrame(frame);
    card.style.removeProperty("--tilt-x");
    card.style.removeProperty("--tilt-y");
  });
});

const header = document.querySelector(".site-header");
const progress = document.querySelector(".scroll-progress");
let scrollFrame = 0;
function updateScroll() {
  scrollFrame = 0;
  header?.classList.toggle("is-scrolled", window.scrollY > 16);
  const available = document.documentElement.scrollHeight - window.innerHeight;
  if (progress) progress.style.transform = `scaleX(${available > 0 ? Math.min(1, Math.max(0, window.scrollY / available)) : 0})`;
}
function scheduleScroll() {
  if (!scrollFrame) scrollFrame = requestAnimationFrame(updateScroll);
}
window.addEventListener("scroll", scheduleScroll, { passive: true });
window.addEventListener("resize", scheduleScroll);
updateScroll();

const navLinks = [...document.querySelectorAll(".nav-links a[href^='#']")];
const sections = [...document.querySelectorAll("main > section[id]")];
if ("IntersectionObserver" in window && navLinks.length) {
  const visibleSections = new Set();
  const observer = new IntersectionObserver((entries) => {
    entries.forEach((entry) => {
      if (entry.isIntersecting) visibleSections.add(entry.target);
      else visibleSections.delete(entry.target);
    });
    const active = sections.find((section) => visibleSections.has(section));
    navLinks.forEach((link) => {
      if (active && link.hash === `#${active.id}`) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    });
  }, { rootMargin: "-15% 0px -50% 0px", threshold: 0 });
  sections.forEach((section) => observer.observe(section));
}

function retryDeadline(response) {
  const value = response.headers.get("Retry-After");
  if (!value) return Date.now() + 60000;
  const seconds = Number(value);
  const deadline = Number.isFinite(seconds) ? Date.now() + Math.max(0, seconds) * 1000 : Date.parse(value);
  return Number.isFinite(deadline) ? Math.max(Date.now(), deadline) : Date.now() + 60000;
}
async function responseMessage(response, fallback) {
  try {
    const result = await response.json();
    const message = typeof result.message === "string" ? result.message : fallback;
    return !response.ok && typeof result.request_id === "string" ? `${message} (Reference: ${result.request_id})` : message;
  } catch { return fallback; }
}

const contactForm = document.querySelector("#contact-form");
if (contactForm) {
  const feedback = document.querySelector("#form-feedback");
  const submit = contactForm.querySelector(".submit-button");
  const label = submit.querySelector(".button-label");
  const counter = document.querySelector("#message-counter");
  const fields = contactForm.elements;
  let sending = false;
  let blockedUntil = 0;
  let cooldownTimer;
  function updateCounter() {
    // JS length counts UTF-16 units; iteration counts the same Unicode scalars as Rust chars().
    const count = [...fields.message.value].length;
    counter.textContent = `${count} / 2000 characters`;
    counter.dataset.state = count > 2000 ? "error" : "";
    fields.message.setCustomValidity(count > 2000 ? "Message must contain at most 2000 characters." : "");
    fields.name.setCustomValidity([...fields.name.value.trim()].length > 100 ? "Name must contain at most 100 characters." : "");
  }
  fields.message.addEventListener("input", updateCounter);
  fields.name.addEventListener("input", updateCounter);
  function updateSubmit() {
    clearTimeout(cooldownTimer);
    const remaining = Math.ceil((blockedUntil - Date.now()) / 1000);
    submit.disabled = sending || remaining > 0;
    label.textContent = sending ? "Sending…" : remaining > 0 ? `Try again in ${remaining}s` : "Send message";
    if (remaining > 0) cooldownTimer = setTimeout(updateSubmit, 1000);
  }
  contactForm.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (sending || Date.now() < blockedUntil) return;
    updateCounter();
    if (!contactForm.reportValidity()) return;
    const payload = { name: fields.name.value.trim(), email: fields.email.value.trim(), message: fields.message.value.trim() };
    if (!payload.name || !payload.message) {
      toast("Please fill in your name and message.", "error");
      return;
    }
    sending = true;
    contactForm.setAttribute("aria-busy", "true");
    feedback.textContent = "Sending your message.";
    updateSubmit();
    const inputs = [fields.name, fields.email, fields.message];
    inputs.forEach((input) => { input.disabled = true; });
    try {
      const response = await fetch("/api/contact", {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload),
      });
      if (response.status === 429) blockedUntil = retryDeadline(response);
      const message = await responseMessage(response, "Unable to send your message. Please try again.");
      toast(message, response.ok ? "success" : "error");
      if (response.ok) { contactForm.reset(); updateCounter(); }
    } catch {
      toast("Unable to send your message. Check your connection and try again.", "error");
    } finally {
      sending = false;
      inputs.forEach((input) => { input.disabled = false; });
      contactForm.removeAttribute("aria-busy");
      feedback.textContent = "";
      updateSubmit();
    }
  });
  updateCounter();
}

const year = document.querySelector("#year");
if (year) year.textContent = new Date().getFullYear();

const adminForm = document.querySelector("#admin-form");
if (adminForm) {
  const tokenInput = document.querySelector("#admin-token");
  const remember = document.querySelector("#remember-token");
  const loadButton = adminForm.querySelector("button");
  const moreButton = document.querySelector("#load-more");
  const feedback = document.querySelector("#admin-feedback");
  const messageList = document.querySelector("#message-list");
  const searchWrap = document.querySelector("#message-search-wrap");
  const searchInput = document.querySelector("#message-search");
  const filterGroup = document.querySelector("#message-filters");
  let messages = [];
  let nextCursor = null;
  let activeToken = "";
  let busy = false;
  let filter = "all";
  let blockedUntil = 0;
  let retryTimer;

  try {
    const saved = sessionStorage.getItem("portfolio-admin-token");
    if (saved) { tokenInput.value = saved; remember.checked = true; }
  } catch { /* Session storage is optional. */ }
  function storeToken() {
    try {
      if (remember.checked) sessionStorage.setItem("portfolio-admin-token", tokenInput.value.trim());
      else sessionStorage.removeItem("portfolio-admin-token");
    } catch { /* Keep credentials in memory if storage is blocked. */ }
  }
  remember.addEventListener("change", storeToken);
  tokenInput.addEventListener("input", storeToken);

  function updateControls() {
    clearTimeout(retryTimer);
    const remaining = Math.ceil((blockedUntil - Date.now()) / 1000);
    const disabled = busy || remaining > 0;
    loadButton.disabled = disabled;
    moreButton.disabled = disabled;
    tokenInput.disabled = busy;
    remember.disabled = busy;
    messageList.querySelectorAll("button").forEach((button) => { button.disabled = disabled; });
    if (remaining > 0) retryTimer = setTimeout(updateControls, 1000);
  }
  function showError(message) {
    feedback.dataset.state = "error";
    feedback.textContent = message;
  }
  async function handleError(response) {
    if (response.status === 429) blockedUntil = retryDeadline(response);
    showError(await responseMessage(response, `Request failed (HTTP ${response.status}).`));
  }
  function filterMessages() {
    const query = searchInput.value.trim().toLocaleLowerCase();
    let visible = 0;
    messageList.querySelectorAll(".message-card").forEach((card) => {
      card.hidden = !card.dataset.search.includes(query) || (filter === "unread" && card.dataset.read === "true");
      if (!card.hidden) visible += 1;
    });
    const unread = messages.filter((message) => !message.is_read).length;
    feedback.dataset.state = "";
    feedback.textContent = `${visible} shown · ${messages.length} loaded · ${unread} unread.${messages.length === 0 ? " Your inbox is empty." : ""}`;
  }
  function actionButton(label, className, handler) {
    const button = element("button", className, label);
    button.type = "button";
    button.addEventListener("click", handler);
    return button;
  }
  async function sendAction(method, message, card, button) {
    if (busy || Date.now() < blockedUntil) return;
    const hadFocus = card.contains(document.activeElement);
    let focusTarget = hadFocus ? button : null;
    busy = true;
    updateControls();
    try {
      const response = await fetch(`/api/messages/${encodeURIComponent(message.id)}`, {
        method, headers: { "x-admin-token": activeToken },
      });
      if (!response.ok) { await handleError(response); return; }
      if (method === "DELETE") {
        const visibleCards = [...messageList.querySelectorAll(".message-card:not([hidden])")];
        const index = visibleCards.indexOf(card);
        const nextFocus = visibleCards[index + 1]?.querySelector("button") || visibleCards[index - 1]?.querySelector("button") || loadButton;
        if (!reducedMotion.matches && typeof card.animate === "function") {
          await card.animate([{ opacity: 1, transform: "translateX(0)" }, { opacity: 0, transform: "translateX(18px)" }], { duration: 180, fill: "forwards" }).finished.catch(() => {});
        }
        card.remove();
        messages = messages.filter((item) => item.id !== message.id);
        if (hadFocus) focusTarget = nextFocus;
      } else {
        message.is_read = true;
        card.dataset.read = "true";
        card.querySelector(".message-badge")?.remove();
        const nextFocus = card.querySelector(".message-delete");
        button.remove();
        if (hadFocus) focusTarget = filter === "unread" ? loadButton : nextFocus;
      }
      filterMessages();
    } catch {
      showError("Could not update message. Check your connection and try again.");
    } finally {
      busy = false;
      updateControls();
      focusTarget?.focus();
    }
  }
  function createMessageCard(message) {
    const card = element("article", "message-card");
    card.dataset.read = String(Boolean(message.is_read));
    card.dataset.search = [message.name, message.email, message.message].map((value) => String(value ?? "")).join(" ").toLocaleLowerCase();
    const header = element("div", "message-card-header");
    const sender = element("div");
    const title = element("div", "message-title");
    title.append(element("h2", "", String(message.name ?? "Unknown sender")));
    if (!message.is_read) title.append(element("span", "message-badge", "New"));
    sender.append(title, element("p", "message-email", String(message.email ?? "")));
    const date = element("time", "message-date");
    const timestamp = new Date(Number(message.time) * 1000);
    if (!Number.isNaN(timestamp.getTime())) {
      date.dateTime = timestamp.toISOString();
      date.textContent = timestamp.toLocaleString();
    } else date.textContent = "Date unavailable";
    header.append(sender, date);
    const actions = element("div", "message-card-actions");
    if (!message.is_read) actions.append(actionButton("Mark as read", "message-action", (event) => sendAction("PATCH", message, card, event.currentTarget)));
    actions.append(actionButton("Delete", "message-action message-delete", (event) => {
      if (window.confirm("Delete this message? This action cannot be undone.")) sendAction("DELETE", message, card, event.currentTarget);
    }));
    card.append(header, element("p", "message-body", String(message.message ?? "")), actions);
    return card;
  }
  function skeletons() {
    return Array.from({ length: 3 }, () => {
      const card = element("div", "message-skeleton");
      card.setAttribute("aria-hidden", "true");
      for (let i = 0; i < 3; i += 1) card.append(element("span", "skeleton-line"));
      return card;
    });
  }
  async function loadMessages(append = false) {
    if (busy || Date.now() < blockedUntil || (append && nextCursor === null)) return;
    const token = append ? activeToken : tokenInput.value.trim();
    if (!token) { tokenInput.focus(); return; }
    const restoreMoreFocus = append && document.activeElement === moreButton;
    let focusAfterLoad = false;
    busy = true;
    feedback.textContent = "";
    feedback.dataset.state = "";
    if (!append) {
      messages = [];
      nextCursor = null;
      activeToken = "";
      searchWrap.hidden = true;
      filterGroup.hidden = true;
      moreButton.hidden = true;
      messageList.replaceChildren();
    }
    const placeholders = skeletons();
    messageList.append(...placeholders);
    messageList.setAttribute("aria-busy", "true");
    updateControls();
    try {
      const url = append ? `/api/messages?before_id=${encodeURIComponent(nextCursor)}` : "/api/messages";
      const response = await fetch(url, { headers: { "x-admin-token": token } });
      if (!response.ok) { await handleError(response); return; }
      const result = await response.json();
      // Older deployments return a bare array; pagination is simply unavailable there.
      const items = Array.isArray(result) ? result : result?.items;
      if (!Array.isArray(items) || items.some((item) => !item || !Number.isSafeInteger(item.id))) {
        showError("The server returned an invalid messages list.");
        return;
      }
      activeToken = token;
      storeToken();
      nextCursor = !Array.isArray(result) && Number.isSafeInteger(result.next_cursor) && result.next_cursor > 0 ? result.next_cursor : null;
      const known = new Set(messages.map((item) => item.id));
      items.forEach((message) => {
        if (!known.has(message.id)) {
          known.add(message.id);
          messages.push(message);
          messageList.append(createMessageCard(message));
        }
      });
      searchWrap.hidden = false;
      filterGroup.hidden = false;
      moreButton.hidden = nextCursor === null;
      focusAfterLoad = restoreMoreFocus && moreButton.hidden;
      filterMessages();
    } catch {
      showError("Could not load messages. Check your connection and try again.");
    } finally {
      placeholders.forEach((node) => node.remove());
      messageList.removeAttribute("aria-busy");
      busy = false;
      updateControls();
      if (focusAfterLoad) loadButton.focus();
    }
  }
  adminForm.addEventListener("submit", (event) => { event.preventDefault(); loadMessages(); });
  moreButton.addEventListener("click", () => loadMessages(true));
  searchInput.addEventListener("input", filterMessages);
  filterGroup.querySelectorAll("button").forEach((button) => button.addEventListener("click", () => {
    filter = button.dataset.filter;
    filterGroup.querySelectorAll("button").forEach((chip) => chip.setAttribute("aria-pressed", String(chip === button)));
    filterMessages();
  }));
}
