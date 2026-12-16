//! 検証済みのグラフを、1枚で完結する HTML にする。
//!
//! HTML の中には、正規化したグラフ（`host::graph_json`）と、それを動かす小さな JavaScript の
//! 実行系が入っている。ブラウザで開くと、30fps で動き、キー入力を受け付ける。
//! JavaScript の実行系は `host::run_with_input` と同じ規則で書いてあり、同じ入力に対して
//! 同じ結果になることを、テストと同じシナリオで確かめている。

use crate::host::{graph_json, Graph};

/// `</script>` で埋め込みが壊れないよう、`</` を `<\/` にする（JSON として有効）。
fn script_safe(s: &str) -> String {
    s.replace("</", "<\\/")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn render_html(title: &str, source: &str, graph: &Graph) -> String {
    TEMPLATE
        .replace("__TITLE__", &html_escape(title))
        .replace("__SOURCE__", &html_escape(source))
        .replace("__GRAPH__", &script_safe(&graph_json(graph)))
}

const TEMPLATE: &str = r##"<!doctype html>
<html lang="ja">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>__TITLE__</title>
<style>
  :root { color-scheme: light dark; --bg: #fafaf7; --fg: #222; --grid: #0000001a; --axis: #00000040; --panel: #f0efe9; }
  @media (prefers-color-scheme: dark) { :root { --bg: #1b1b1a; --fg: #e8e6df; --grid: #ffffff1a; --axis: #ffffff40; --panel: #262624; } }
  body { margin: 0; padding: 16px; background: var(--bg); color: var(--fg); font: 14px/1.5 system-ui, sans-serif; }
  main { max-width: 960px; margin: 0 auto; display: grid; gap: 16px; grid-template-columns: minmax(0, 480px) minmax(0, 1fr); align-items: start; }
  @media (max-width: 760px) { main { grid-template-columns: 1fr; } }
  h1 { font-size: 16px; font-weight: 600; margin: 0; grid-column: 1 / -1; }
  svg { width: 100%; height: auto; background: var(--bg); border: 1px solid var(--axis); border-radius: 8px; display: block; touch-action: none; }
  .lbl { fill: var(--fg); font: 11px system-ui, sans-serif; text-anchor: middle; opacity: .7; }
  .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; margin-top: 8px; }
  button { font: inherit; padding: 2px 12px; background: var(--panel); color: var(--fg); border: 1px solid var(--axis); border-radius: 6px; cursor: pointer; user-select: none; touch-action: none; }
  button.on { background: var(--fg); color: var(--bg); }
  #info { font-variant-numeric: tabular-nums; opacity: .75; }
  .hint { opacity: .6; font-size: 12px; margin-top: 4px; }
  pre { margin: 0; padding: 12px; background: var(--panel); border-radius: 8px; overflow: auto; font: 12px/1.6 ui-monospace, monospace; white-space: pre; }
</style>
<main>
  <h1>__TITLE__</h1>
  <section>
    <svg id="s" viewBox="-200 -200 400 400" role="img" aria-label="図形のアニメーション">
      <g stroke="var(--grid)" stroke-width="1"><path d="M-200 -100H200M-200 100H200M-100 -200V200M100 -200V200"/></g>
      <path d="M-200 0H200M0 -200V200" stroke="var(--axis)" stroke-width="1"/>
    </svg>
    <div class="row">
      <button id="play" type="button">一時停止</button>
      <button id="reset" type="button">最初から</button>
      <span id="info"></span>
    </div>
    <div class="row" id="keys"></div>
    <div class="hint" id="hint"></div>
  </section>
  <pre>__SOURCE__</pre>
</main>

<script id="sim">
// ---- 実行系（Rust の host::run_with_input と同じ規則）-------------------------------
// 1フレーム = 1/30 秒。起動順は BeginPlay（最初のフレームだけ）、KeyDown、KeyUp、KeyHeld、Tick。
// 同じ種類のイベントノードは名前の昇順。データ辺は引数に勝つ。
function makeSim(G) {
  const DT = 1 / 30;
  const shapes = [], idx = {}, vars = {}, members = {}, cur = {}, breaking = new Set();
  let frame = 0, t = 0, steps = 0, prev = new Set();

  const evalIn = (node, pin, depth = 0) => {
    if (depth > 64) throw new Error('データ辺が深すぎる（循環？）');
    const src = (G.dataSrc[node] || {})[pin];
    if (src) return evalOut(src[0], src[1], depth + 1);
    const a = G.args[node] || {};
    if (pin in a) return a[pin];
    const d = G.defaults[G.types[node]] || {};
    if (pin in d) return d[pin];
    throw new Error(`${node}.${pin} に値がない`);
  };
  const num = (n, p, d) => { const v = evalIn(n, p, d); if (typeof v !== 'number') throw new Error(`${n}.${p}: 数値が必要`); return v; };
  const str = (n, p, d) => { const v = evalIn(n, p, d); if (typeof v !== 'string') throw new Error(`${n}.${p}: 文字列が必要`); return v; };

  const evalOut = (node, pin, depth) => {
    switch (G.types[node]) {
      case 'Square': case 'Circle': case 'Rect': return { ref: node };
      case 'ForEach': {
        const g = evalIn(node, 'group', depth);
        if (!g || typeof g !== 'object') throw new Error(`${node}.group が図形ではない`);
        if (!(node in cur)) throw new Error(`${node}.item は繰り返しの外では使えない`);
        return { ref: members[g.ref][cur[node]] };
      }
      case 'Overlaps': {
        const a = shapeAt(node, 'a'), b = shapeAt(node, 'b');
        // 軸に平行な矩形どうしの重なり判定（円は外接する正方形、回転は無視）。隠れた図形は重ならない
        return a.visible && b.visible && Math.abs(a.x - b.x) < (a.w + b.w) / 2 && Math.abs(a.y - b.y) < (a.h + b.h) / 2;
      }
      case 'Time': return t;
      case 'Sin': return num(node, 'amp', depth) * Math.sin(num(node, 'x', depth) * num(node, 'freq', depth));
      case 'Clamp': return Math.min(Math.max(num(node, 'x', depth), num(node, 'min', depth)), num(node, 'max', depth));
      case 'GetPosition': { const s = target(node); return pin === 'x' ? s.x : s.y; }
      case 'Add': return num(node, 'a', depth) + num(node, 'b', depth);
      case 'Mul': return num(node, 'a', depth) * num(node, 'b', depth);
      case 'Greater': return num(node, 'a', depth) > num(node, 'b', depth);
      case 'Less': return num(node, 'a', depth) < num(node, 'b', depth);
      case 'GetVariable': { const k = str(node, 'name', depth); return k in vars ? vars[k] : 0; }
      default: throw new Error(`型 ${G.types[node]} は値を出力しない`);
    }
  };
  const shapeAt = (node, pin) => {
    const v = evalIn(node, pin);
    if (!v || typeof v !== 'object') throw new Error(`${node}.${pin} が図形ではない`);
    if (!(v.ref in idx)) throw new Error(`${node}.${pin}: '${v.ref}' は単体の図形ではない（ForEach で回す）`);
    return shapes[idx[v.ref]];
  };
  const target = node => shapeAt(node, 'target');

  const fire = (node, pin, depth) => {
    for (const nx of ((G.execNext[node] || {})[pin] || [])) run(nx[0], nx[1], depth + 1);
  };
  const run = (node, inPin, depth) => {
    if (depth > 256) throw new Error('実行が深すぎる（循環？）');
    if (++steps > 100000) throw new Error('1フレームの実行ステップが多すぎる');
    if (inPin === 'break') {
      if (!(node in cur)) throw new Error(`${node}.break は繰り返しの外では使えない`);
      breaking.add(node);
      return;
    }
    switch (G.types[node]) {
      case 'AddPosition': { const s = target(node); s.x += num(node, 'dx'); s.y += num(node, 'dy'); return fire(node, 'then', depth); }
      case 'SetPosition': { const s = target(node); s.x = num(node, 'x'); s.y = num(node, 'y'); return fire(node, 'then', depth); }
      case 'Hide': { target(node).visible = false; return fire(node, 'then', depth); }
      case 'AddRotation': { const s = target(node); s.angle += num(node, 'deg'); return fire(node, 'then', depth); }
      case 'SetColor': { const s = target(node); s.color = str(node, 'color'); return fire(node, 'then', depth); }
      case 'SetVariable': { vars[str(node, 'name')] = evalIn(node, 'value'); return fire(node, 'then', depth); }
      case 'Branch': { const c = evalIn(node, 'condition'); if (typeof c !== 'boolean') throw new Error(`${node}.condition: 真偽値が必要`); return fire(node, c ? 'true' : 'false', depth); }
      case 'ForEach': {
        const g = evalIn(node, 'group');
        if (!g || typeof g !== 'object') throw new Error(`${node}.group が図形ではない`);
        const n = members[g.ref].length;
        for (let i = 0; i < n; i++) { cur[node] = i; fire(node, 'body', depth); if (breaking.delete(node)) break; }
        delete cur[node];
        return fire(node, 'done', depth);
      }
      case 'Sequence': for (const p of ['then_0', 'then_1', 'then_2', 'then_3']) fire(node, p, depth); return;
      default: throw new Error(`型 ${G.types[node]} は実行できない`);
    }
  };

  const ofType = ty => Object.keys(G.types).filter(n => G.types[n] === ty).sort();
  for (const n of ofType('Square').concat(ofType('Circle'), ofType('Rect')).sort()) {
    const ty = G.types[n];
    const [w, h] = ty === 'Rect' ? [num(n, 'w'), num(n, 'h')] : [num(n, 'size'), num(n, 'size')];
    const label = evalIn(n, 'label');
    let count = 1, cols = 1, sx = 0, sy = 0;
    if (ty === 'Rect') {
      count = Math.min(Math.max(Math.round(num(n, 'count')), 1), 1000);
      cols = Math.max(Math.round(num(n, 'cols')), 0) || count;
      sx = num(n, 'step_x'); sy = num(n, 'step_y');
    }
    const x0 = num(n, 'x'), y0 = num(n, 'y'), keys = [];
    for (let i = 0; i < count; i++) {
      const key = count === 1 ? n : `${n}#${i}`;
      idx[key] = shapes.length;
      shapes.push({ name: key, kind: ty.toLowerCase(), x: x0 + (i % cols) * sx, y: y0 + Math.floor(i / cols) * sy, w, h,
        angle: num(n, 'angle'), color: str(n, 'color'), visible: true, label });
      keys.push(key);
    }
    members[n] = keys;
  }
  const begin = ofType('BeginPlay'), tick = ofType('Tick');
  const keyed = {};
  for (const ty of ['KeyDown', 'KeyUp', 'KeyHeld']) keyed[ty] = ofType(ty).map(n => [n, str(n, 'key')]);

  return {
    shapes,
    vars,
    keys: [...new Set(['KeyDown', 'KeyUp', 'KeyHeld'].flatMap(ty => keyed[ty].map(([, k]) => k)))],
    get frame() { return frame; },
    step(held) {
      t = frame * DT; steps = 0;
      try {
        if (frame === 0) for (const b of begin) fire(b, 'then', 0);
        for (const [n, k] of keyed.KeyDown) if (held.has(k) && !prev.has(k)) fire(n, 'then', 0);
        for (const [n, k] of keyed.KeyUp) if (!held.has(k) && prev.has(k)) fire(n, 'then', 0);
        for (const [n, k] of keyed.KeyHeld) if (held.has(k)) fire(n, 'then', 0);
        for (const n of tick) fire(n, 'then', 0);
      } catch (e) { throw new Error(`フレーム ${frame}: ${e.message}`); }
      prev = new Set(held); frame++;
    },
    snapshot() { return shapes.map(s => ({ ...s })); },
  };
}
</script>

<script id="ui">
const G = __GRAPH__;
const NS = 'http://www.w3.org/2000/svg';
const svg = document.getElementById('s');
const info = document.getElementById('info');
const play = document.getElementById('play');
const mk = (tag, attrs) => { const e = document.createElementNS(NS, tag); for (const k in attrs) e.setAttribute(k, attrs[k]); return e; };

let sim, items = [], held = new Set(), playing = true, timer = null, failed = null;

function build() {
  items.forEach(it => it.outer.remove());
  items = sim.shapes.map(s => {
    const outer = mk('g', {}), inner = mk('g', {});
    const body = s.kind === 'circle' ? mk('circle', {}) : mk('rect', {});
    inner.appendChild(body);
    let needle = null;
    if (s.kind === 'circle') {     // 回転が見えるように、円には中心から縁への線を引く
      needle = mk('line', { x1: 0, y1: 0, y2: 0, stroke: 'rgba(0,0,0,.45)', 'stroke-width': 2 });
      inner.appendChild(needle);
    }
    const label = mk('text', { class: 'lbl' });
    label.textContent = s.name;
    outer.append(inner, label);
    svg.appendChild(outer);
    return { outer, inner, body, needle, label, kind: s.kind };
  });
}

function draw() {
  sim.shapes.forEach((s, k) => {
    const it = items[k];
    it.outer.setAttribute('transform', `translate(${s.x} ${-s.y})`);   // y は上向きが正
    it.inner.setAttribute('transform', `rotate(${-s.angle})`);
    it.outer.setAttribute('visibility', s.visible ? 'visible' : 'hidden');
    it.label.setAttribute('visibility', s.label ? 'visible' : 'hidden');
    it.body.setAttribute('fill', s.color);
    if (it.kind === 'circle') {
      it.body.setAttribute('r', s.w / 2);
      it.needle.setAttribute('x2', s.w / 2);
    } else {
      it.body.setAttribute('x', -s.w / 2); it.body.setAttribute('y', -s.h / 2);
      it.body.setAttribute('width', s.w);  it.body.setAttribute('height', s.h);
    }
    it.label.setAttribute('y', s.h / 2 + 14);
  });
  const keys = [...held].join(' ') || '-';
  const vs = Object.entries(sim.vars).map(([k, v]) => `${k}=${v}`).join(' ');
  info.textContent = failed ? `実行エラー: ${failed}` : `フレーム ${sim.frame}  t = ${(sim.frame / 30).toFixed(2)} 秒  押下中: ${keys}` + (vs ? `  変数: ${vs}` : '');
}

function tick() {
  if (failed) return;
  try { sim.step(held); } catch (e) { failed = e.message; stop(); }
  draw();
}
function start() { clearInterval(timer); timer = setInterval(tick, 1000 / 30); play.textContent = '一時停止'; }
function stop() { clearInterval(timer); play.textContent = '再生'; }
function restart() { failed = null; held.clear(); sim = makeSim(G); build(); syncButtons(); draw(); if (playing) start(); }

play.onclick = () => { playing = !playing; playing ? start() : stop(); };
document.getElementById('reset').onclick = restart;

// ---- キー入力 -------------------------------------------------------------------
const norm = k => k === ' ' ? 'Space' : (k.length === 1 ? k.toLowerCase() : k);
const buttons = {};
function syncButtons() { for (const k in buttons) buttons[k].classList.toggle('on', held.has(k)); }
function press(k) { held.add(k); syncButtons(); }
function release(k) { held.delete(k); syncButtons(); }
const used = new Set(makeSim(G).keys);

document.addEventListener('keydown', e => {
  const k = norm(e.key);
  if (!used.has(k)) return;
  e.preventDefault();
  press(k);
});
document.addEventListener('keyup', e => {
  const k = norm(e.key);
  if (used.has(k)) { e.preventDefault(); release(k); }
});
window.addEventListener('blur', () => { held.clear(); syncButtons(); });

const keysRow = document.getElementById('keys');
for (const k of [...used].sort()) {          // 画面上のボタンでも押せる（タッチや、キーが届かない環境のため）
  const b = document.createElement('button');
  b.type = 'button'; b.textContent = k;
  b.addEventListener('pointerdown', e => { e.preventDefault(); b.setPointerCapture(e.pointerId); press(k); });
  for (const ev of ['pointerup', 'pointercancel']) b.addEventListener(ev, () => release(k));
  keysRow.appendChild(b); buttons[k] = b;
}
document.getElementById('hint').textContent = used.size
  ? 'キーが効かないときは、画面を一度クリックしてください。下のボタンでも押せます。'
  : 'このプログラムにはキー入力がありません。';

restart();
</script>
</html>
"##;
