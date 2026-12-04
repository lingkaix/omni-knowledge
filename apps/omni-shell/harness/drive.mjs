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
await send("Page.navigate", { url });
await new Promise((resolve) => setTimeout(resolve, 400));

async function evaluate(expression) {
  const result = await send("Runtime.evaluate", { expression, returnByValue: true });
  if (result.exceptionDetails) {
    throw new Error(JSON.stringify(result.exceptionDetails));
  }
  return result.result ? result.result.value : null;
}

const posts = await evaluate("window.__posts || []");
process.stdout.write(`${JSON.stringify({ posts })}\n`);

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
      await evaluate(
        `window.dispatchEvent(new MessageEvent('message', { data: ${encoded} }))`,
      );
    } else if (command.filter) {
      const grep = JSON.stringify(command.filter.grep);
      const tags = JSON.stringify(command.filter.tags);
      await evaluate(`
        document.getElementById('omni-grep').value = ${grep};
        document.getElementById('omni-tags').value = ${tags};
        document.getElementById('omni-filters').requestSubmit();
      `);
      const posted = await evaluate("window.__posts || []");
      process.stdout.write(`${JSON.stringify({ posts: posted })}\n`);
    } else if (command.nodes) {
      const readNodes = `({
        ready: document.getElementById('omni-shell-ready') ? document.getElementById('omni-shell-ready').textContent : '',
        hits: document.getElementById('omni-hits') ? document.getElementById('omni-hits').textContent : '',
        reader: document.getElementById('knowledge-ui') ? document.getElementById('knowledge-ui').textContent : ''
      })`;
      let nodes = await evaluate(readNodes);
      const deadline = Date.now() + 2000;
      while (!(nodes && nodes.reader && nodes.reader.includes("Search pages")) && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 50));
        nodes = await evaluate(readNodes);
      }
      const posted = await evaluate("window.__posts || []");
      process.stdout.write(`${JSON.stringify({ nodes, posts: posted })}\n`);
      socket.close();
      process.exit(0);
    }
  }
}
