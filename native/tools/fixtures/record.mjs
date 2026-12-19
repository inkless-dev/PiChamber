#!/usr/bin/env node
// Record real PiChamber server traffic into fixtures for the native client.
//
// Usage (server must run with the demo HOME so the fixture project is trusted):
//   node native/tools/fixtures/record.mjs --base http://127.0.0.1:3902 \
//     --home /root/pcdemo/home --project /root/pcdemo/folders/native-fixtures \
//     --out native/tools/fixtures/recorded [scenario ...]
//
// Scenarios: markdown thinking tools long error (default: all).
// For each scenario it writes:
//   <name>.events.jsonl  one line per SSE frame: {"t": ms since prompt, "data": "<raw json>"}
//   <name>.rest.json     create / prompt / detail / messages responses
// The raw `data` string is kept byte-for-byte so tests exercise the real wire format.

import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  if (i < 0) return fallback;
  const [value] = args.splice(i, 2).slice(1);
  return value;
};
const base = opt('base', 'http://127.0.0.1:3902');
const home = resolve(opt('home', '/root/pcdemo/home'));
const project = resolve(opt('project', '/root/pcdemo/folders/native-fixtures'));
const out = resolve(opt('out', join(here, 'recorded')));
const ALL = {
  markdown: 'markdown Summarise the billing client review.',
  thinking: 'thinking Why does the settings test fail?',
  tools: 'tools Look around the project and leave a note.',
  long: 'long Write the full design doc.',
  error: 'error Try something that fails.',
};
const scenarios = args.length ? args : Object.keys(ALL);
const MODEL = { providerId: 'fixtures', modelId: 'fixture-model' };

function setupProject() {
  mkdirSync(join(project, '.pi', 'extensions'), { recursive: true });
  copyFileSync(join(here, 'fixture-model.ts'), join(project, '.pi', 'extensions', 'fixture-model.ts'));
  if (!existsSync(join(project, '.git'))) {
    writeFileSync(join(project, 'README.md'), '# Native fixtures\n\nA throwaway project the fixture recorder talks to.\n');
    execFileSync('git', ['init', '-q'], { cwd: project });
    execFileSync('git', ['add', '-A'], { cwd: project });
    execFileSync('git', ['-c', 'user.name=Fixtures', '-c', 'user.email=fixtures@example.invalid', 'commit', '-qm', 'init'], { cwd: project });
  }
  const trustFile = join(home, '.pi', 'agent', 'trust.json');
  const trust = existsSync(trustFile) ? JSON.parse(readFileSync(trustFile, 'utf8')) : {};
  if (!trust[project]) {
    trust[project] = true;
    writeFileSync(trustFile, `${JSON.stringify(trust, null, 2)}\n`);
  }
}

async function api(method, path, body) {
  const res = await fetch(base + path, {
    method,
    headers: body === undefined ? {} : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let json;
  try { json = text ? JSON.parse(text) : null; } catch { json = text; }
  if (!res.ok) throw new Error(`${method} ${path} -> ${res.status} ${text.slice(0, 300)}`);
  return { status: res.status, body: json };
}

/** Open the SSE stream and call onFrame(rawData) per data frame. Resolves once connected. */
async function openStream(onFrame, signal) {
  const res = await fetch(`${base}/api/pi/events?capabilities=events.streamEpoch`, {
    headers: { accept: 'text/event-stream' },
    signal,
  });
  if (!res.ok) throw new Error(`events -> ${res.status}`);
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  (async () => {
    let buf = '';
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += decoder.decode(value, { stream: true });
        let i;
        while ((i = buf.indexOf('\n\n')) >= 0) {
          const frame = buf.slice(0, i);
          buf = buf.slice(i + 2);
          if (/^event: heartbeat/m.test(frame)) continue;
          const data = frame.split('\n').filter((l) => l.startsWith('data:')).map((l) => l.slice(5).replace(/^ /, '')).join('\n');
          if (data) onFrame(data);
        }
      }
    } catch (error) {
      if (!signal.aborted) console.error('stream error', error);
    }
  })();
}

async function record(name) {
  const frames = [];
  let start = 0;
  let sessionId = null;
  let sawBusy = false;
  let settle;
  const idle = new Promise((r) => { settle = r; });
  const ctrl = new AbortController();
  await openStream((data) => {
    const t = start ? Date.now() - start : 0;
    let event;
    try { event = JSON.parse(data); } catch { return; }
    if (sessionId && event.sessionId && event.sessionId !== sessionId) return;
    frames.push({ t, data });
    if (event.name === 'session.lifecycle' && event.sessionId === sessionId) {
      if (event.payload?.state === 'busy') sawBusy = true;
      else if (sawBusy && ['idle', 'error', 'interrupted'].includes(event.payload?.state)) settle();
    }
  }, ctrl.signal);

  const runtime = await api('GET', '/api/pi/runtime');
  const created = await api('POST', '/api/pi/sessions', { cwd: project, model: MODEL, title: `fixture ${name}` });
  sessionId = created.body.session?.id ?? created.body.id;
  // Drop frames from other sessions recorded before the id was known.
  for (let i = frames.length - 1; i >= 0; i--) {
    const sid = JSON.parse(frames[i].data).sessionId;
    if (sid && sid !== sessionId) frames.splice(i, 1);
  }
  const streamEpoch = created.body.streamEpoch ?? runtime.body.streamEpoch;
  start = Date.now();
  const prompt = await api('POST', `/api/pi/sessions/${sessionId}/prompt`, {
    sessionId,
    text: ALL[name],
    messageId: randomUUID(),
    operationId: randomUUID(),
    streamEpoch,
  });
  const timeout = setTimeout(() => { console.error(`${name}: timed out waiting for idle`); settle(); }, 120_000);
  await idle;
  clearTimeout(timeout);
  await new Promise((r) => setTimeout(r, 400));
  ctrl.abort();
  const detail = await api('GET', `/api/pi/sessions/${sessionId}`);
  const messages = await api('GET', `/api/pi/sessions/${sessionId}/messages`).catch((e) => ({ error: String(e) }));

  writeFileSync(join(out, `${name}.events.jsonl`), frames.map((f) => JSON.stringify(f)).join('\n') + '\n');
  writeFileSync(join(out, `${name}.rest.json`), `${JSON.stringify({ runtime: runtime.body, create: created.body, prompt: prompt.body, detail: detail.body, messages: messages.body ?? messages }, null, 2)}\n`);
  const names = {};
  for (const f of frames) { const n = JSON.parse(f.data).name; names[n] = (names[n] ?? 0) + 1; }
  console.log(`${name}: ${frames.length} frames, ${((frames.at(-1)?.t ?? 0) / 1000).toFixed(1)}s`, names);
}

setupProject();
mkdirSync(out, { recursive: true });
for (const name of scenarios) {
  if (!ALL[name]) throw new Error(`unknown scenario ${name}`);
  await record(name);
}
