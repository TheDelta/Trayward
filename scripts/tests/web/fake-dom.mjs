// A tiny document for the page's tests: it records what the page builds (elements, their
// text, attributes, listeners) and does nothing else. No HTML parser: whatever text is set
// stays text, which is what the page relies on.

export class Text {
  constructor(text) {
    this.nodeType = 3;
    this.data = String(text);
    this.parentNode = null;
  }

  get textContent() {
    return this.data;
  }

  set textContent(value) {
    this.data = String(value);
  }

  isEqualNode(other) {
    return other?.nodeType === 3 && other.data === this.data;
  }
}

/** An element's style: its properties, and custom ones as the CSSOM sets them. */
class Style {
  setProperty(name, value) {
    this[name] = String(value);
  }
}

/** A list of pairs (or an object) as sorted JSON: equal when they hold the same. */
const sorted = (entries) => JSON.stringify([...entries].sort());

export class Element {
  constructor(doc, tag) {
    this.nodeType = 1;
    this.ownerDocument = doc;
    this.tagName = tag.toUpperCase();
    this.children = [];
    this.childNodes = [];
    this.parentNode = null;
    this.attributes = new Map();
    this.listeners = new Map();
    this.dataset = {};
    this.style = new Style();
    this.className = "";
    this.hidden = false;
    this.disabled = false;
    this.value = "";
  }

  get id() {
    return this.attributes.get("id") ?? "";
  }

  setAttribute(name, value) {
    this.attributes.set(name, String(value));
    this.ownerDocument.log.push(["setAttribute", this.tagName, name, String(value)]);
  }

  getAttribute(name) {
    return this.allAttributes().get(name) ?? null;
  }

  getAttributeNames() {
    return [...this.allAttributes().keys()];
  }

  /** Its attributes with those the page sets as properties, as a browser has them. */
  allAttributes() {
    const all = new Map(this.attributes);
    if (this.className) all.set("class", this.className);
    for (const [key, value] of Object.entries(this.dataset)) all.set(`data-${key}`, String(value));
    const style = Object.entries(this.style);
    if (style.length) all.set("style", sorted(style));
    for (const flag of ["hidden", "disabled"]) if (this[flag]) all.set(flag, "");
    return all;
  }

  append(...nodes) {
    for (const node of nodes) {
      const n = typeof node === "string" ? new Text(node) : node;
      this.insertBefore(n, null);
    }
  }

  before(...nodes) {
    for (const node of nodes) this.parentNode?.insertBefore(node, this);
  }

  remove() {
    this.parentNode?.removeChild(this);
  }

  removeChild(node) {
    this.childNodes = this.childNodes.filter((n) => n !== node);
    this.children = this.children.filter((n) => n !== node);
    node.parentNode = null;
    // A node taken out loses the focus, with any in it.
    for (let n = this.ownerDocument.activeElement; n; n = n.parentNode) {
      if (n === node) this.ownerDocument.activeElement = null;
    }
  }

  /** As the browser's: `node` (taken from where it was) before `ref`, at the end without one. */
  insertBefore(node, ref) {
    // The prototype's, not a test's spy on the parent: moving a node isn't removing one.
    if (node.parentNode) Element.prototype.removeChild.call(node.parentNode, node);
    const at = ref ? this.childNodes.indexOf(ref) : -1;
    this.childNodes.splice(at < 0 ? this.childNodes.length : at, 0, node);
    this.children = this.childNodes.filter((n) => n.nodeType === 1);
    node.parentNode = this;
    return node;
  }

  get firstChild() {
    return this.childNodes[0] ?? null;
  }

  get nextSibling() {
    const siblings = this.parentNode?.childNodes ?? [];
    return siblings[siblings.indexOf(this) + 1] ?? null;
  }

  replaceChildren(...nodes) {
    for (const n of this.childNodes) n.parentNode = null;
    this.childNodes = [];
    this.children = [];
    this.append(...nodes);
  }

  get textContent() {
    return this.childNodes.map((n) => n.textContent).join("");
  }

  set textContent(value) {
    this.replaceChildren(new Text(value));
  }

  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }

  /** As the browser's: the same tag, attributes (class, data, style, hidden too) and children. */
  isEqualNode(other) {
    const same =
      other?.nodeType === 1 &&
      other.tagName === this.tagName &&
      other.className === this.className &&
      other.hidden === this.hidden &&
      other.disabled === this.disabled &&
      sorted(other.attributes) === sorted(this.attributes) &&
      sorted(Object.entries(other.dataset)) === sorted(Object.entries(this.dataset)) &&
      sorted(Object.entries(other.style)) === sorted(Object.entries(this.style)) &&
      other.childNodes.length === this.childNodes.length;
    return same && this.childNodes.every((n, i) => n.isEqualNode(other.childNodes[i]));
  }

  /** Runs the listeners of `type` here and up the tree (as a click bubbles); what they returned. */
  dispatch(type, event = {}) {
    const ev = { type, target: this, defaultPrevented: false, ...event };
    ev.preventDefault = () => {
      ev.defaultPrevented = true;
    };
    const results = [];
    for (let n = this; n; n = n.parentNode) {
      for (const l of n.listeners?.get(type) ?? []) results.push(l(ev));
    }
    for (const l of this.ownerDocument.listeners.get(type) ?? []) results.push(l(ev));
    return results;
  }

  click() {
    return this.dispatch("click");
  }

  focus(options) {
    this.ownerDocument.activeElement = this;
    this.ownerDocument.focused.push(options ?? {});
  }
}

export class Document {
  constructor() {
    this.log = [];
    this.listeners = new Map();
    this.documentElement = { lang: "" };
    this.title = "";
    this.hidden = false;
    this.activeElement = null;
    /** How the focus was set each time (`focus`'s options). */
    this.focused = [];
    this.scrollingElement = { scrollTop: 0, clientHeight: 800, scrollHeight: 800 };
    this.body = new Element(this, "body");
  }

  createElement(tag) {
    this.log.push(["createElement", tag]);
    return new Element(this, tag);
  }

  createTextNode(text) {
    return new Text(text);
  }

  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }

  getElementById(id) {
    return find(this.body, (n) => n.id === id);
  }

  dispatch(type, event = {}) {
    return (this.listeners.get(type) ?? []).map((l) => l({ type, ...event }));
  }
}

/** The first element in `root`'s tree that `test` likes. */
export function find(root, test) {
  if (test(root)) return root;
  for (const c of root.children) {
    const found = find(c, test);
    if (found) return found;
  }
  return null;
}

/** Every element in `root`'s tree that `test` likes. */
export function findAll(root, test, out = []) {
  if (test(root)) out.push(root);
  for (const c of root.children) findAll(c, test, out);
  return out;
}

/** The elements with tag `tag` (lower case) under `root`. */
export function tags(root, tag) {
  return findAll(root, (n) => n.tagName === tag.toUpperCase());
}

/** A document with the page's skeleton (index.html). */
export function skeleton() {
  const d = new Document();
  const box = (tag, id) => {
    const el = d.createElement(tag);
    if (id) el.setAttribute("id", id);
    return el;
  };
  const alerts = box("button", "alerts");
  alerts.hidden = true;
  const notify = box("button", "notify");
  notify.hidden = true;
  d.body.append(
    box("div", "experimental"),
    alerts,
    notify,
    box("p", "connection"),
    box("main", "main"),
  );
  d.log = [];
  return d;
}
