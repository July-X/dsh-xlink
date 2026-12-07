// 首屏终端演示与明暗对比的自动扫动。HTML 里已经是完整内容，脚本只负责播放；
// 无脚本时页面照常可读，prefers-reduced-motion 下不接管。
const calm = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;

const term = document.querySelector('[data-demo]');
if (term && !calm) {
  const lines = [...term.querySelectorAll('.term__line')];
  const texts = lines.map((line) => line.querySelector('[data-type]'));
  const originals = texts.map((node) => node.textContent);
  const toggle = term.querySelector('[data-demo-toggle]');
  const cursor = document.createElement('span');
  cursor.className = 'term__cursor';
  cursor.setAttribute('aria-hidden', 'true');
  let line = 0;
  let char = 0;
  let timer = 0;
  let paused = false;

  const step = () => {
    if (paused) return;
    if (line === lines.length) {
      lines.forEach((item) => item.classList.remove('is-on'));
      line = 0;
      char = 0;
      timer = setTimeout(step, 4200);
      return;
    }
    const node = texts[line];
    if (char === 0) {
      lines[line].classList.add('is-on');
      node.textContent = '';
      node.append(cursor);
    }
    if (char < originals[line].length) {
      node.insertBefore(document.createTextNode(originals[line][char]), cursor);
      char += 1;
      timer = setTimeout(step, 26);
    } else {
      line += 1;
      char = 0;
      timer = setTimeout(step, 460);
    }
  };

  const setPaused = (value) => {
    paused = value;
    toggle.setAttribute('aria-pressed', String(value));
    toggle.textContent = value ? '继续' : '暂停';
    clearTimeout(timer);
    if (value) {
      lines.forEach((item) => item.classList.add('is-on'));
      texts.forEach((node, index) => { node.textContent = originals[index]; });
    } else {
      line = 0;
      char = 0;
      step();
    }
  };

  term.classList.add('term--live');
  toggle.hidden = false;
  toggle.addEventListener('click', () => setPaused(!paused));
  step();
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
