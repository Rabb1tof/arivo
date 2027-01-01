// A single tooltip for all active charts. Reading a sample never calls the server.
import { setText } from './language.js';
import { closestSample } from './history.js';
const PlotProbe = (() => {
  let active = null,
    tip,
    rail,
    dots = [],
    last = -1,
    keyboard = false;
  const clamp = (n, a, b) => Math.max(a, Math.min(b, n));
  function part(cls) {
    const element = document.createElement('div');
    element.className = cls;
    element.hidden = true;
    document.body.append(element);
    return element;
  }
  function hide() {
    if (!active) return;
    active.removeAttribute('aria-describedby');
    active = null;
    last = -1;
    keyboard = false;
    tip.hidden = rail.hidden = true;
    dots.forEach((d) => (d.hidden = true));
  }
  const nearest = (t, n, bars) =>
    clamp(bars ? Math.floor(t * n) : Math.round(t * (n - 1)), 0, n - 1);
  function attach(svg, config) {
    const {
      left = 0,
      right = 0,
      top = 0,
      bottom = 0,
      bars = false,
      positions,
      mini = false,
      lines,
      stamp,
      min = 0,
      max = 100,
    } = config;
    const n = lines[0].values.length;
    if (!n) return;
    svg.classList.add('samplePlot');
    if (!mini) svg.setAttribute('tabindex', '0');
    function show(e, keyIndex) {
      const b = svg.getBoundingClientRect(),
        width = b.width - left - right,
        height = b.height - top - bottom;
      if (width < 1 || height < 1) return;
      const fraction = keyIndex == null ? (e.clientX - b.left - left) / width : 0;
      const i =
        keyIndex ?? (positions ? closestSample(positions, fraction) : nearest(fraction, n, bars));
      if (active === svg && last === i && keyIndex == null) return;
      if (active !== svg) hide();
      active = svg;
      last = i;
      if (!mini) config.select?.(i);
      keyboard = keyIndex != null;
      if (!tip) {
        tip = part('sampleTip');
        tip.id = 'arivoSample';
        tip.setAttribute('role', 'tooltip');
        tip.setAttribute('aria-live', 'polite');
        rail = part('sampleRail');
      }
      if (!mini) svg.setAttribute('aria-describedby', tip.id);
      const ratio = positions?.[i] ?? (bars ? (i + 0.5) / n : n === 1 ? 1 : i / (n - 1)),
        x = b.left + left + width * ratio;
      const y0 = b.top + top;
      Object.assign(rail.style, {
        top: y0 + 'px',
        height: height + 'px',
        left: x + 'px',
        width: (bars ? width / n : 1) + 'px',
      });
      rail.classList.toggle('sampleBand', bars);
      rail.hidden = false;
      const time = document.createElement('div');
      setText(time, stamp(i, n));
      tip.replaceChildren(time);
      let pos = Infinity;
      dots.forEach((d) => (d.hidden = true));
      lines.forEach(({ label, values, color, format }, k) => {
        const v = values[i],
          y = y0 + height * (1 - clamp((v - min) / (max - min || 1), 0, 1));
        if (Number.isFinite(v)) pos = Math.min(pos, y);
        const row = document.createElement('div'),
          dot = document.createElement('i'),
          value = document.createElement('strong');
        dot.style.background = color;
        const name = document.createElement('span');
        setText(name, label);
        setText(value, format(v));
        row.append(dot, name, value);
        tip.append(row);
        if (!bars && Number.isFinite(v)) {
          const d = (dots[k] ??= part('sampleDot'));
          Object.assign(d.style, { left: x + 'px', top: y + 'px', background: color });
          d.hidden = false;
        }
      });
      if (!Number.isFinite(pos)) pos = y0 + height / 2;
      tip.hidden = false;
      const tw = tip.offsetWidth,
        th = tip.offsetHeight;
      const tx = x + 16 + tw < innerWidth - 8 ? x + 16 : x - tw - 16;
      const ty = mini ? b.top - th - 7 : pos - th - 14;
      tip.style.left = clamp(tx, 8, innerWidth - tw - 8) + 'px';
      tip.style.top =
        clamp(ty < 8 ? Math.max(pos + 14, b.top + 8) : ty, 8, innerHeight - th - 8) + 'px';
    }
    let touch = false;
    svg.onpointerdown = (e) => {
      touch = e.pointerType === 'touch' || e.pointerType === 'pen';
      show(e);
    };
    svg.onpointermove = (e) => {
      if (e.pointerType !== 'touch' || touch) show(e);
    };
    svg.onpointerleave = (e) => {
      if (!touch && active === svg && !keyboard) hide();
    };
    svg.onpointercancel = hide;
    svg.onclick = (e) => {
      if (active === svg && last >= 0) config.commit?.(last);
      if (touch && e.detail !== 0) {
        e.stopPropagation();
        e.preventDefault();
      }
    };
    svg.onblur = () => {
      if (active === svg) hide();
    };
    svg.onkeydown = (e) => {
      let i = active === svg ? last : n - 1;
      if (e.key === 'Escape') {
        hide();
        return;
      }
      if (config.commit && (e.key === 'Enter' || e.key === ' ')) {
        e.preventDefault();
        show(null, i);
        config.commit(i);
        return;
      }
      if (e.key === 'Home') i = 0;
      else if (e.key === 'End') i = n - 1;
      else if (e.key === 'ArrowLeft') i = Math.max(0, i - 1);
      else if (e.key === 'ArrowRight') i = Math.min(n - 1, i + 1);
      else return;
      e.preventDefault();
      show(null, i);
    };
    if (active === svg) {
      const i = clamp(last, 0, n - 1),
        was = keyboard;
      show(null, i);
      keyboard = was;
    }
  }
  document.addEventListener(
    'pointerdown',
    (e) => {
      if (active && !active.contains(e.target)) hide();
    },
    true,
  );
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') hide();
  });
  window.addEventListener('scroll', hide, true);
  window.addEventListener('resize', hide);
  window.addEventListener('blur', hide);
  return { attach, hide, nearest };
})();
export { PlotProbe };
