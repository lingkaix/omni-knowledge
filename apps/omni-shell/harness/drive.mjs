import { readFileSync } from "node:fs";

const portFile = process.argv[2];
const url = process.argv[3];
const port = readFileSync(portFile, "utf8").trim().split("\n")[0];
const list = await fetch(`http://127.0.0.1:${port}/json/list`).then((response) => response.json());
const page = list.find((item) => item.webSocketDebuggerUrl);
if (!page) {
  console.error("no page");
  process.exit(2);
}
const socket = new WebSocket(page.webSocketDebuggerUrl);
let next = 1;
const pending = new Map();
function send(method, params) {
  const id = next++;
  socket.send(JSON.stringify({ id, method, params }));
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
  });
}
socket.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    const waiter = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) waiter.reject(new Error(JSON.stringify(message.error)));
    else waiter.resolve(message.result);
  }
});
await new Promise((resolve) => socket.addEventListener("open", resolve));
await send("Page.enable");
await send("Runtime.enable");
await send("DOM.enable");
await send("Page.navigate", { url });

async function evaluate(expression) {
  const result = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (result.exceptionDetails) {
    throw new Error(JSON.stringify(result.exceptionDetails));
  }
  return result.result ? result.result.value : null;
}

const readNodes = `({
  query: document.getElementById('omni-query')?.value ?? '',
  hits: document.getElementById('omni-hits') ? document.getElementById('omni-hits').textContent : '',
  refresh: document.getElementById('omni-refresh-status') ? document.getElementById('omni-refresh-status').textContent : '',
  tags: document.getElementById('omni-tags') ? document.getElementById('omni-tags').value : '',
  reader: document.getElementById('knowledge-ui') ? document.getElementById('knowledge-ui').textContent : '',
  buttons: [...document.querySelectorAll('#knowledge-ui button')].map((item) => item.dataset.path?.split('/').pop() ?? item.textContent.trim()),
  paths: [...document.querySelectorAll('ul[aria-label="Pages"] button[data-path]')].map(item => item.dataset.path),
  history: (() => {
    const status = document.getElementById('omni-history-status');
    const rows = [...document.querySelectorAll('#omni-history-list li')].map((item) => {
      const time = item.querySelector('time');
      if (!time?.dateTime || !Number.isFinite(Date.parse(time.dateTime)) || new Date(time.dateTime).toLocaleString() !== time.textContent)
        throw new Error('missing or incorrect local history time');
      return item.textContent + ' ' + time.dateTime;
    });
    return (status ? status.textContent : '') + '\\n' + rows.join('\\n');
  })(),
  facts: (() => { const el = document.querySelector('.knowledge-ui-facts'); return el ? el.textContent : ''; })(),
  factPairs: (() => {
    const pairs = {};
    for (const row of document.querySelectorAll('.knowledge-ui-facts div')) {
      const name = row.querySelector('dt') ? row.querySelector('dt').textContent : '';
      const value = row.querySelector('dd') ? row.querySelector('dd').textContent : '';
      if (name) pairs[name] = value;
    }
    return pairs;
  })(),
  layout: (() => {
    const body = document.querySelector('.knowledge-ui-body');
    const facts = document.querySelector('.knowledge-ui-facts');
    if (!body || !facts) return '';
    const bodyBox = body.getBoundingClientRect();
    const factsBox = facts.getBoundingClientRect();
    const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
    const documentBox = body.closest('.knowledge-ui-document').getBoundingClientRect();
    const visible = (el, box) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true }) &&
      box.width > 0 && box.height > 0 && box.bottom > 0 && box.top < innerHeight &&
      box.left >= 0 && box.right <= innerWidth + 1;
    if (!visible(body, bodyBox) || !visible(facts, factsBox) || Math.abs(factsBox.width - 15 * rem) > 1) return '';
    const wide = documentBox.width >= 47 * rem;
    if (wide && bodyBox.right <= factsBox.left + 1) return innerWidth + ':beside';
    if (!wide && factsBox.left > bodyBox.left && factsBox.left < bodyBox.right &&
        Math.abs(factsBox.right - documentBox.right) <= 1 && Math.abs(factsBox.top - bodyBox.top) <= 1 &&
        !facts.closest('[aria-modal="true"], dialog:modal')) return innerWidth + ':overlay';
    return '';
  })(),
  draft: (() => { const el = document.querySelector('textarea[aria-label="Page body"]'); return el ? el.value : ''; })(),
  settings: document.getElementById('omni-refresh-status') ? document.getElementById('omni-refresh-status').textContent : ''
})`;

async function snapshot() {
  const posts = await evaluate("window.__posts || []");
  const nodes = await evaluate(readNodes);
  return { posts, nodes };
}

let posts = [];
const deadline = Date.now() + 2000;
do {
  const snap = await snapshot();
  posts = snap.posts;
  if (posts.some((item) => String(item).includes('"op":"browse"'))) break;
  await new Promise((resolve) => setTimeout(resolve, 50));
} while (Date.now() < deadline);
const first = await snapshot();
process.stdout.write(`${JSON.stringify(first)}\n`);

async function typeInto(selector, text, enter) {
  const encoded = JSON.stringify(selector);
  const box = await evaluate(`(() => {
    const el = document.querySelector(${encoded});
    if (!el) return null;
    el.scrollIntoView({ block: "center", inline: "center" });
    el.focus();
    const rect = el.getBoundingClientRect();
    return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
  })()`);
  if (!box) throw new Error(`focus ${selector}`);
  await send("Input.dispatchMouseEvent", {
    type: "mousePressed",
    x: box.x,
    y: box.y,
    button: "left",
    clickCount: 1,
  });
  await send("Input.dispatchMouseEvent", {
    type: "mouseReleased",
    x: box.x,
    y: box.y,
    button: "left",
    clickCount: 1,
  });
  if (text) await send("Input.insertText", { text });
  const value = await evaluate(`document.querySelector(${encoded}).value`);
  if (value !== text) throw new Error(`typed ${JSON.stringify(value)} into ${selector}`);
  if (enter) {
    const key = {
      key: "Enter",
      code: "Enter",
      text: "\r",
      unmodifiedText: "\r",
      windowsVirtualKeyCode: 13,
      nativeVirtualKeyCode: 13,
    };
    await send("Input.dispatchKeyEvent", { type: "keyDown", ...key });
    await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
  }
}

/** Select Grep alone from the initial full-text state and submit a single tagged query. */
async function search({ text, grep, sources, tags }) {
  const controls = await evaluate(`(() => {
    const bm25 = document.querySelector('#omni-bm25');
    const regex = document.querySelector('#omni-grep');
    const selected = (el) => el.checked ?? (el.getAttribute('aria-pressed') === 'true');
    if (!bm25 || !regex || !selected(bm25) || selected(regex)) return false;
    if (document.querySelectorAll('#omni-query').length !== 1 || document.querySelectorAll('#omni-hits').length > 1) return false;
    if (${Boolean(grep)}) regex.click();
    return true;
  })()`);
  if (!controls) throw new Error('single search must start with Full text only');
  if (grep) await clickText('Full text');
  if (sources) {
    await evaluate(`(() => {
      const label = [...document.querySelectorAll('label, button')].find(el => el.textContent.trim() === 'Include sources');
      if (!label) return; // Ordinary libraries have no governed opt-in.
      const input = label.control ?? label;
      if (!(input.checked ?? (input.getAttribute('aria-pressed') === 'true'))) label.click();
    })()`);
  }
  if (tags) await typeInto('#omni-tags', tags, false);
  await typeInto('#omni-query', text, true);
}

/** Activate the displayed reader button by its exact accessible text. */
async function clickText(text) {
  const wanted = JSON.stringify(text);
  const clicked = await evaluate(`(() => {
    const buttons = [...document.querySelectorAll('#knowledge-ui button')];
    const button = buttons.find((item) => (item.dataset.path?.split('/').pop() ?? item.textContent.trim()) === ${wanted});
    if (!button) return false;
    button.click();
    return true;
  })()`);
  if (!clicked) throw new Error(`click ${text}`);
}

process.stdin.setEncoding("utf8");
/** Inspect the open narrow Facts panel, then prove Close leaves the reading surface usable. */
async function inspectFacts() {
  const before = await evaluate(`(() => {
    const button = [...document.querySelectorAll('article button')].find(el => el.textContent.trim() === 'Facts');
    const body = document.querySelector('.knowledge-ui-body');
    if (!button || !body || button.getAttribute('aria-expanded') !== 'false' || document.querySelector('.knowledge-ui-facts'))
      throw new Error('narrow Facts must start closed');
    const width = body.getBoundingClientRect().width;
    button.click();
    return width;
  })()`);
  await evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))');
  const open = await snapshot();
  await evaluate(`(async () => {
    const button = [...document.querySelectorAll('article button')].find(el => el.textContent.trim() === 'Facts');
    const panel = document.querySelector('.knowledge-ui-facts[aria-label="Page facts"]');
    const close = [...panel.querySelectorAll('button')].find(el => el.textContent.trim() === 'Close');
    const body = document.querySelector('.knowledge-ui-body');
    const sameWidth = () => Math.abs(body.getBoundingClientRect().width - ${before}) <= 1;
    const reachable = el => {
      const box = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2));
    };
    if (!sameWidth() || button.getAttribute('aria-expanded') !== 'true' || !close || !reachable(close))
      throw new Error('Facts displaced the body or Close is unreachable');
    close.click();
    await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    if (document.activeElement !== button || button.getAttribute('aria-expanded') !== 'false' ||
        panel.isConnected || !sameWidth() || !reachable(body)) throw new Error('Facts blocked reading after Close');
    const edit = [...document.querySelectorAll('article button')].find(el => el.textContent.trim() === 'Edit');
    if (edit && !reachable(edit)) throw new Error('Facts blocked Edit');
  })()`);
  return open;
}

let buffer = "";
for await (const chunk of process.stdin) {
  buffer += chunk;
  let newline = buffer.indexOf("\n");
  while (newline >= 0) {
    const line = buffer.slice(0, newline);
    buffer = buffer.slice(newline + 1);
    newline = buffer.indexOf("\n");
    if (!line) continue;
    const command = JSON.parse(line);
    if (command.inspectFacts) {
      process.stdout.write(`${JSON.stringify(await inspectFacts())}\n`);
      continue;
    }
    if (command.deliver) {
      const encoded = JSON.stringify(command.deliver);
      await evaluate(`window.dispatchEvent(new MessageEvent('message', { data: ${encoded} }))`);
    } else if (command.deliverBatch) {
      const encoded = JSON.stringify(command.deliverBatch);
      await evaluate(`for (const data of ${encoded}) window.dispatchEvent(new MessageEvent('message', { data }))`);
    } else if (command.clickSelector) {
      const encoded = JSON.stringify(command.clickSelector);
      const clicked = await evaluate(`(() => {
        const node = document.querySelector(${encoded});
        if (!node) return false;
        node.click();
        return true;
      })()`);
      if (!clicked) throw new Error(`click selector ${command.clickSelector}`);
    } else if (command.search) {
      await search(command.search);
    } else if (command.refreshAndSearch) {
      await clickText('Search pages');
      await evaluate(`document.querySelector('#omni-refresh').click()`);
    } else if (command.key) {
      await typeInto(command.key.selector, command.key.text, Boolean(command.key.enter));
    } else if (command.click) {
      await clickText(command.click);
    } else if (command.reset) {
      await evaluate(`(async () => {
        if (innerWidth < 800) {
          const browse = [...document.querySelectorAll('button')].find(item => item.textContent.trim() === 'Browse');
          if (!browse) throw new Error('missing narrow Browse');
          browse.click();
          await new Promise(done => requestAnimationFrame(done));
        }
        const clear = [...document.querySelectorAll('#knowledge-ui button')].find(item => item.textContent.trim() === 'Clear search');
        if (clear) clear.click();
        const folders = [...document.querySelectorAll('button[data-path][aria-expanded="true"]')];
        for (const folder of folders.reverse()) folder.click();
        return folders.length;
      })()`);
    } else if (command.viewport) {
      await send("Emulation.setDeviceMetricsOverride", {
        width: command.viewport.width,
        height: command.viewport.height,
        deviceScaleFactor: 1,
        mobile: false,
      });
    } else if (command.append) {
      const selector = command.append.selector;
      const extra = command.append.text;
      const encoded = JSON.stringify(selector);
      const box = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        if (!el) return null;
        el.scrollIntoView({ block: "center", inline: "center" });
        el.focus();
        const rect = el.getBoundingClientRect();
        return { x: rect.x + Math.min(rect.width / 2, 24), y: rect.y + Math.min(rect.height / 2, 16) };
      })()`);
      if (!box) throw new Error(`focus ${selector}`);
      await send("Input.dispatchMouseEvent", {
        type: "mousePressed",
        x: box.x,
        y: box.y,
        button: "left",
        clickCount: 1,
      });
      await send("Input.dispatchMouseEvent", {
        type: "mouseReleased",
        x: box.x,
        y: box.y,
        button: "left",
        clickCount: 1,
      });
      const endKey = {
        key: "End",
        code: "End",
        windowsVirtualKeyCode: 35,
        nativeVirtualKeyCode: 35,
        modifiers: 2,
      };
      await send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...endKey });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...endKey });
      const before = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        el.focus();
        const end = el.value.length;
        el.setSelectionRange(end, end);
        return el.value;
      })()`);
      await send("Input.insertText", { text: extra });
      const value = await evaluate(`document.querySelector(${encoded}).value`);
      if (value !== `${before}${extra}`) {
        throw new Error(`append ${JSON.stringify(value)}`);
      }
    } else if (command.backspace || command.deleteText) {
      const encoded = JSON.stringify("textarea[aria-label=\"Page body\"]");
      const needle = command.deleteText ? JSON.stringify(command.deleteText) : "null";
      const changed = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        if (!el) return "missing";
        el.focus();
        const before = el.value;
        const needle = ${needle};
        let start;
        let end;
        if (needle === null) {
          if (before.length === 0) return "empty";
          start = before.length - 1;
          end = before.length;
        } else {
          start = before.indexOf(needle);
          if (start < 0) return "absent";
          end = start + needle.length;
        }
        el.setSelectionRange(start, end);
        document.execCommand("delete");
        const value = el.value;
        const expected = before.slice(0, start) + before.slice(end);
        return value === expected ? "ok" : "mismatch";
      })()`);
      if (changed !== "ok") throw new Error(`edit ${changed}`);
    } else if (command.insertBefore) {
      const selector = command.insertBefore.selector;
      const encoded = JSON.stringify(selector);
      const before = JSON.stringify(command.insertBefore.before);
      const extra = command.insertBefore.text;
      const placed = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        if (!el) return null;
        el.focus();
        const at = el.value.indexOf(${before});
        if (at < 0) return null;
        el.setSelectionRange(at, at);
        return el.value;
      })()`);
      if (typeof placed !== "string") throw new Error(`insert before ${command.insertBefore.before}`);
      await send("Input.insertText", { text: extra });
      const value = await evaluate(`document.querySelector(${encoded}).value`);
      const at = placed.indexOf(command.insertBefore.before);
      const expected = placed.slice(0, at) + extra + placed.slice(at);
      if (value !== expected) throw new Error(`insert ${JSON.stringify(value)}`);
    } else if (command.undoDelete) {
      const encoded = JSON.stringify("textarea[aria-label=\"Page body\"]");
      const needle = JSON.stringify(command.undoDelete);
      const removed = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        if (!el) return "missing";
        el.focus();
        const before = el.value;
        const start = before.indexOf(${needle});
        if (start < 0) return "absent";
        el.setSelectionRange(start, start + ${needle}.length);
        document.execCommand("delete");
        return el.value === before ? "stuck" : "ok";
      })()`);
      if (removed !== "ok") throw new Error(`undo delete ${removed}`);
      const undoKey = {
        key: "z",
        code: "KeyZ",
        windowsVirtualKeyCode: 90,
        nativeVirtualKeyCode: 90,
        modifiers: 2,
      };
      await send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...undoKey });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...undoKey });
      const restored = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        if (el.value.includes(${needle})) return "ok";
        document.execCommand("undo");
        return el.value.includes(${needle}) ? "ok" : "lost";
      })()`);
      if (restored !== "ok") throw new Error(`undo ${restored}`);
    } else if (command.press) {
      const encoded = JSON.stringify(command.press);
      const clicked = await evaluate(`(() => {
        const el = document.querySelector(${encoded});
        if (!el) return false;
        el.click();
        return true;
      })()`);
      if (!clicked) throw new Error(`press ${command.press}`);
    } else if (command.exit) {
      socket.close();
      process.exit(0);
    }
    const snap = await snapshot();
    process.stdout.write(`${JSON.stringify(snap)}\n`);
  }
}
