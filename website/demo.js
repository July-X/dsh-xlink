// 首屏操作回放与明暗对比的自动扫动。HTML 里已经是完整内容，脚本只负责播放；
// 无脚本时六个场景照常可读，prefers-reduced-motion 下不接管。
const calm = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;

const demo = document.querySelector('[data-demo]');
if (demo && !calm) {
  const scenes = [...demo.querySelectorAll('[data-scene]')];
  const steps = [...demo.querySelectorAll('[data-step]')];
  const counter = demo.querySelector('[data-demo-index]');
  const toggle = demo.querySelector('[data-demo-toggle]');
  const cursor = document.createElement('span');
  cursor.className = 'term__cursor';
  cursor.setAttribute('aria-hidden', 'true');
  demo.querySelectorAll('[data-type]').forEach((node) => { node.dataset.full = node.textContent; });
  let timers = [];
  let current = 0;
  let paused = false;

  const clear = () => {
    timers.forEach((timer) => clearTimeout(timer));
    timers = [];
  };
  const later = (ms, run) => { timers.push(setTimeout(run, ms)); };

  // 暂停时把当前场景补到终态：操作全点亮、输入框补全。
  const settle = (scene) => {
    scene.querySelectorAll('[data-hit]').forEach((hit) => hit.classList.add('is-on'));
    const node = scene.querySelector('[data-type]');
    if (node) node.textContent = node.dataset.full;
    cursor.remove();
  };

  const enter = (index) => {
    if (paused) return;
    if (index === scenes.length) {
      later(3600, () => enter(0));
      return;
    }
    current = index;
    const scene = scenes[index];
    scenes.forEach((item, n) => item.classList.toggle('is-on', n === index));
    steps.forEach((item, n) => item.classList.toggle('is-on', n === index));
    demo.dataset.rail = scene.dataset.rail;
    counter.textContent = String(index).padStart(2, '0');
    demo.classList.toggle('has-tagline', index >= 1);
    scene.querySelectorAll('[data-hit]').forEach((hit) => hit.classList.remove('is-on'));

    let at = 350;
    const node = scene.querySelector('[data-type]');
    if (node) {
      const full = node.dataset.full;
      node.textContent = '';
      node.append(cursor);
      for (let i = 0; i < full.length; i += 1) {
        later(at + i * 70, () => node.insertBefore(document.createTextNode(full[i]), cursor));
      }
      at += full.length * 70 + 350;
    }
    const pace = Number(scene.dataset.pace) || 600;
    scene.querySelectorAll('[data-hit]').forEach((hit) => {
      later(at, () => hit.classList.add('is-on'));
      at += pace;
    });
    later(at + 1300, () => enter(index + 1));
  };

  const setPaused = (value) => {
    paused = value;
    toggle.setAttribute('aria-pressed', String(value));
    toggle.textContent = value ? '继续' : '暂停';
    clear();
    if (value) settle(scenes[current]);
    else enter(current);
  };

  demo.classList.add('is-live');
  toggle.hidden = false;
  toggle.addEventListener('click', () => setPaused(!paused));
  enter(0);
}

const compare = document.querySelector('.compare');
if (compare && !calm) {
  const range = compare.querySelector('.compare-range');
  const toggle = compare.closest('.stage')?.querySelector('[data-compare-toggle]');
  let playing = false;
  let frame = 0;
  let origin = 0;

  // 复用 site.js 监听 input 的同一套更新，分割线与 aria-valuetext 都跟着走。
  const paint = (value) => {
    range.value = String(Math.round(value));
    range.dispatchEvent(new Event('input'));
  };
  const loop = (now) => {
    if (!playing) return;
    paint(50 + 38 * Math.sin(((now - origin) / 1000) * 0.9));
    frame = requestAnimationFrame(loop);
  };
  const setPlaying = (value) => {
    playing = value;
    toggle.setAttribute('aria-pressed', String(value));
    toggle.textContent = value ? '停止演示' : '自动演示';
    cancelAnimationFrame(frame);
    if (value) {
      origin = performance.now();
      frame = requestAnimationFrame(loop);
    } else {
      paint(50);
    }
  };

  toggle.hidden = false;
  toggle.addEventListener('click', () => setPlaying(!playing));
  range.addEventListener('pointerdown', () => playing && setPlaying(false));
  range.addEventListener('keydown', () => playing && setPlaying(false));
}
