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
  const result = await send("Runtime.evaluate", { expression, returnByValue: true });
  if (result.exceptionDetails) {
    throw new Error(JSON.stringify(result.exceptionDetails));
  }
  return result.result ? result.result.value : null;
}

const readNodes = `({
  ready: document.getElementById('omni-shell-ready') ? document.getElementById('omni-shell-ready').textContent : '',
  hits: document.getElementById('omni-hits') ? document.getElementById('omni-hits').textContent : '',
  refresh: document.getElementById('omni-refresh-status') ? document.getElementById('omni-refresh-status').textContent : '',
  grep: document.getElementById('omni-grep') ? document.getElementById('omni-grep').value : '',
  tags: document.getElementById('omni-tags') ? document.getElementById('omni-tags').value : '',
  reader: document.getElementById('knowledge-ui') ? document.getElementById('knowledge-ui').textContent : '',
  buttons: [...document.querySelectorAll('#knowledge-ui button')].map((item) => item.textContent.trim()),
  history: (() => {
    const status = document.getElementById('omni-history-status');
    const rows = [...document.querySelectorAll('#omni-history-list li')].map((item) => item.textContent);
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
    const beside = bodyBox.right <= factsBox.left + 1;
    return window.innerWidth + ':' + (beside ? 'beside' : 'stacked');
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

async function clickText(text) {
  const wanted = JSON.stringify(text);
  const clicked = await evaluate(`(() => {
    const buttons = [...document.querySelectorAll('#knowledge-ui button')];
    const button = buttons.find((item) => item.textContent.trim() === ${wanted});
    if (!button) return false;
    button.click();
    return true;
  })()`);
  if (!clicked) throw new Error(`click ${text}`);
}

process.stdin.setEncoding("utf8");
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
    } else if (command.key) {
      await typeInto(command.key.selector, command.key.text, Boolean(command.key.enter));
    } else if (command.click) {
      await clickText(command.click);
    } else if (command.reset) {
      await evaluate(`(() => {
        const backs = [...document.querySelectorAll('#knowledge-ui button')].filter((item) => item.textContent.trim() === 'Back');
        for (const button of backs) button.click();
        return backs.length;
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
    } else if (command.setFile) {
      const documentNode = await send("DOM.getDocument", { depth: 1 });
      const selected = await send("DOM.querySelector", {
        nodeId: documentNode.root.nodeId,
        selector: command.setFile.selector,
      });
      if (!selected.nodeId) throw new Error(`file input ${command.setFile.selector}`);
      await send("DOM.setFileInputFiles", {
        nodeId: selected.nodeId,
        files: [command.setFile.path],
      });
    } else if (command.exit) {
      socket.close();
      process.exit(0);
    }
    const snap = await snapshot();
    process.stdout.write(`${JSON.stringify(snap)}\n`);
  }
}
