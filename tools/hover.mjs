// Rests a real pointer at a spot in the broadway page, then saves what Chrome shows (tooltips
// included), through headless Chrome's DevTools protocol.
//   node tools/hover.mjs PORT POSFILE OUT.png   (waits up to 30 s for POSFILE to hold "x y")
import { readFileSync, writeFileSync, existsSync } from "node:fs";
const [port, posfile, out] = process.argv.slice(2);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 300 && !existsSync(posfile); i++) await sleep(100);
if (!existsSync(posfile)) {
  console.log("nothing to hover: the app has no such row");
  process.exit(1);
}
await sleep(100);
const [x, y] = readFileSync(posfile, "utf8").trim().split(/\s+/).map(Number);
const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const ws = new WebSocket(pages.find((p) => p.type === "page").webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let id = 0;
const send = (method, params = {}) =>
  new Promise((r) => {
    const n = ++id;
    ws.addEventListener("message", function h(e) {
      const m = JSON.parse(e.data);
      if (m.id === n) {
        ws.removeEventListener("message", h);
        r(m.result);
      }
    });
    ws.send(JSON.stringify({ id: n, method, params }));
  });
const shot = async (file) => writeFileSync(file, Buffer.from((await send("Page.captureScreenshot")).data, "base64"));
await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x - 6, y });
await sleep(100);
await shot(out.replace(/\.png$/, "-before.png"));
await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
await sleep(1500);
await shot(out);
ws.close();
