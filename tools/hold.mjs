// The steps of tools/hold_check.sh: moves a real pointer through headless Chrome's DevTools
// protocol, changes the sessions, and reads the app's list back from OUT/live.
//   node tools/hold.mjs PORT OUT
import { readFileSync, writeFileSync, existsSync } from "node:fs";
const [port, out] = process.argv.slice(2);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 300 && !existsSync(`${out}/live`); i++) await sleep(100);
if (!existsSync(`${out}/live`)) {
  console.log("FAIL: the app never showed its list (if the display crashed, run it again)");
  process.exit(1);
}
const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const ws = new WebSocket(pages.find((p) => p.type === "page").webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let id = 0;
const mouse = (type, x, y, more = {}) =>
  new Promise((r) => {
    const n = ++id;
    ws.addEventListener("message", function h(e) {
      if (JSON.parse(e.data).id === n) {
        ws.removeEventListener("message", h);
        r();
      }
    });
    ws.send(JSON.stringify({ id: n, method: "Input.dispatchMouseEvent", params: { type, x, y, ...more } }));
  });

const agents = `${out}/demo/agents.json`;
const home = `${out}/demo/home`;
const read = () => JSON.parse(readFileSync(agents, "utf8"));
const setState = (id, state) => writeFileSync(`${home}/.claude/jobs/${id}/state.json`, JSON.stringify({ state, needs: state === "blocked" ? "Allow it?" : "" }));
const change = (f) => {
  const rows = read();
  writeFileSync(agents, JSON.stringify(f(rows) ?? rows));
};
const faq = { pid: 1, cwd: `${home}/code/notes-site`, kind: "background", id: "0a0b0c0d", sessionId: "88888888-8888-4888-8888-888888888888", name: "Write the FAQ", status: "busy", startedAt: Date.now() };

// the running part of the list: "# name" is a heading, "name (project)" a row that says its project
const list = () => {
  const got = [];
  for (const line of readFileSync(`${out}/live`, "utf8").split("\n")) {
    const [, key, name, caption] = line.split("\t");
    if (!key || key.startsWith("Head:") || line.startsWith("message")) break;
    got.push(key.startsWith("Repo:") ? `# ${name}` : caption ? `${name} (${caption})` : name);
  }
  return got;
};
let failed = 0;
const expect = async (what, want, secs = 14) => {
  let got;
  for (let i = 0; i < secs * 4; i++) {
    got = list();
    if (JSON.stringify(got) === JSON.stringify(want)) {
      console.log(`ok ${what}`);
      return;
    }
    await sleep(250);
  }
  failed = 1;
  console.log(`FAIL ${what}\n  want ${want.join(" | ")}\n  got  ${got.join(" | ")}`);
};
const expectSelected = (what, want) => {
  const got = readFileSync(`${out}/live`, "utf8").split("\n").find((l) => l.startsWith("*"))?.split("\t")[2];
  if (got !== want) failed = 1;
  console.log(got === want ? `ok ${what}` : `FAIL ${what}\n  want ${want}\n  got  ${got}`);
};

const start = ["# web-app", "Release notes v2.4", "Checkout page tests", "# plane", "Handoff folders", "Keyboard covers the field", "Dark mode (notes-site)"];
await expect("what needs you is first; a project folded earlier still shows its only session", start);

const [x, y] = readFileSync(`${out}/pos`, "utf8").trim().split(/\s+/).map(Number);
await mouse("mouseMoved", x - 6, y);
await mouse("mouseMoved", x, y);
await sleep(1000);
setState("a1b2c3d4", "blocked"); // in plane: now needs you
change((rows) => {
  Object.assign(rows.find((r) => r.id === "a1b2c3d4"), { status: "idle", state: "blocked" });
  const r = rows.find((r) => r.id === "c3d4e5f6"); // in web-app: working again
  r.status = "busy";
  delete r.state;
  rows.push(faq); // a second session in notes-site
});
setState("c3d4e5f6", "working");
const held = [...start, "Write the FAQ (notes-site)"];
await expect("pointer on the list: rows stay, a new session goes last and names its project", held);
await sleep(12000); // past the next full refresh
await expect("pointer on the list: still the same 12 s later", held, 1);
change((rows) => rows.filter((r) => r.id !== "e5f6a7b8")); // web-app is down to one
await expect("pointer on the list: a project down to one session keeps its heading", held.filter((r) => r !== "Checkout page tests"));
// fold web-app and open it again (its heading is the row above the pointer): the projects
// keep their places, though "plane" is the urgent one by now
const click = async () => {
  for (const type of ["mousePressed", "mouseReleased"]) await mouse(type, x, y - 30, { button: "left", clickCount: 1 });
  await sleep(1200);
};
const rest = ["# plane", "Handoff folders", "Keyboard covers the field", "Dark mode (notes-site)", "Write the FAQ (notes-site)"];
await click();
await expect("a held project folded by a click: its heading and the others stay", ["# web-app", ...rest], 2);
await click();
await expect("opened again: its session is back under it", ["# web-app", "Release notes v2.4", ...rest], 2);

await mouse("mouseMoved", 700, 400);
await expect("pointer gone: sorted; the second session brings back the folded heading", ["# plane", "Keyboard covers the field", "Handoff folders", "# notes-site", "Release notes v2.4 (web-app)"]);
expectSelected("the heading that was selected is gone: its session is selected", "Release notes v2.4");
change((rows) => rows.filter((r) => r.id !== "0a0b0c0d"));
const single = ["# plane", "Keyboard covers the field", "Handoff folders", "Dark mode (notes-site)", "Release notes v2.4 (web-app)"];
await expect("back to one session: it shows again", single);

// a click in the list (on the plane heading, twice: closed and open again), then the pointer leaves
await click();
await click();
await mouse("mouseMoved", 700, 400);
const clicked = Date.now();
setState("c3d4e5f6", "blocked");
setState("a1b2c3d4", "done");
change((rows) => {
  Object.assign(rows.find((r) => r.id === "c3d4e5f6"), { status: "idle", state: "blocked" });
  rows.find((r) => r.id === "a1b2c3d4").state = "done";
});
await sleep(5000);
await expect(`${Math.round((Date.now() - clicked) / 1000)} s after a click: the order waits`, single, 1);
await expect("a while after it: sorted", ["Release notes v2.4 (web-app)", "# plane", "Keyboard covers the field", "Handoff folders", "Dark mode (notes-site)"], 25);
ws.close();
process.exit(failed);
