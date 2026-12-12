import { nextTick } from 'vue';

// 只移动选中底色；快速连选时，从上一帧实际画到的位置接着走。
export const vSlideSelection = {
  beforeUpdate(root, { value, oldValue }) {
    if (value === oldValue || window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const from = root.querySelector('.selection-ink')?.getBoundingClientRect();
    if (!from?.width) return;
    nextTick(() => {
      const ink = root.querySelector('.selection-ink');
      const to = ink?.getBoundingClientRect();
      if (!to?.width || !ink.animate) return;
      ink.animate([
        { transform: `translate(${from.left - to.left}px, ${from.top - to.top}px) scaleX(${from.width / to.width})` },
        { transform: 'none' },
      ], { duration: 230, easing: 'cubic-bezier(.2, .8, .2, 1)' });
    });
  },
};
