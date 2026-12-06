// Run with playwright-cli on the settings preview. No live services are called.
async (page) => {
  const check = (condition, reason) => { if (!condition) throw Error(reason); };
  const button = name => page.getByRole('button', {name, exact:true});
  const control = name => page.getByRole('switch', {name, exact:true});
  const transformX = element => new DOMMatrixReadOnly(getComputedStyle(element).transform).m41;
  const source = control('显示选中原文');
  const sourceThumb = page.locator('.switch').filter({has:source}).locator('.switch-thumb');

  const slide = async (input, action) => {
    await input.evaluate(element => {
      const track = element.nextElementSibling;
      const thumb = track.firstElementChild;
      window.__tylSwitchFrames = new Promise((resolve, reject) => {
        const transitions = new Set();
        const onTransition = event => transitions.add(event.propertyName);
        track.addEventListener('transitionrun', onTransition);
        const timeout = setTimeout(() => {
          track.removeEventListener('transitionrun', onTransition);
          reject(Error('Switch did not produce an animation sample'));
        }, 2200);
        element.addEventListener('change', () => {
          const frames = [];
          const start = performance.now();
          const sample = () => {
            const connected = thumb.isConnected;
            const style = getComputedStyle(thumb);
            const a = thumb.getBoundingClientRect();
            const b = track.getBoundingClientRect();
            frames.push({
              connected,
              x: connected ? new DOMMatrixReadOnly(style.transform).m41 : null,
              centerError: a.top + a.height / 2 - (b.top + b.height / 2),
              color: getComputedStyle(track).backgroundColor,
            });
            if (performance.now() - start < 295) requestAnimationFrame(sample);
            else {
              clearTimeout(timeout);
              track.removeEventListener('transitionrun', onTransition);
              resolve({frames, transitions:[...transitions]});
            }
          };
          requestAnimationFrame(sample);
        }, {once:true});
      });
    });
    await action();
    return page.evaluate(() => window.__tylSwitchFrames);
  };
  const assertSlide = ({frames, transitions}, direction) => {
    const visible = frames.filter(frame => frame.connected);
    // Confirm the native transitions ran independently of how many frames the host paints.
    check(transitions.includes('transform'), 'thumb transform transition did not run');
    check(transitions.includes('background-color'), 'track color transition did not run');
    check(visible.length > 0, 'switch was removed before the slide could be observed');
    check(visible.every(frame => Math.abs(frame.centerError) < .6), 'thumb drifted vertically');
    check(visible.slice(1).every((frame, i) => direction * (frame.x - visible[i].x) > -.1), 'thumb bounced or changed direction');
    return visible.filter(frame => frame.x > .2 && frame.x < 14.8).length;
  };

  await page.setViewportSize({width:960,height:740});
  await page.emulateMedia({reducedMotion:'reduce'});
  await button('通用').waitFor();
  check(await page.getByText('控件动效', {exact:true}).count() === 0, 'motion preference still occupies space in Settings');
  check(await button('保存更改').isDisabled(), 'always-on motion marked settings as dirty');
  const measurePage = () => page.locator('.content-scroll').evaluate(el => ({
    groups: el.querySelectorAll('section.group').length, viewHeight: el.clientHeight, contentHeight: el.scrollHeight,
  }));
  const general = await measurePage();
  await button('取词').click();
  await source.waitFor();
  const enableFrames = assertSlide(await slide(source, () => source.click()), 1);
  check(await source.isChecked() && (await sourceThumb.evaluate(transformX)) === 15, 'switch did not settle in the on position');
  const disableFrames = assertSlide(await slide(source, () => source.press('Space')), -1);
  check(!(await source.isChecked()) && (await sourceThumb.evaluate(transformX)) === 0, 'keyboard switch did not settle in the off position');
  check(await source.evaluate(el => getComputedStyle(el.nextElementSibling).outlineStyle === 'solid'), 'keyboard focus ring is missing');

  await button('通用').click();
  await button('深色').click();
  await button('翻译').click();
  const translation = await measurePage();
  const add = button('添加 AI 引擎');
  await add.scrollIntoViewIfNeeded();
  await page.mouse.move(2, 2);
  const spark = add.locator('.add-ai-spark');
  const animationCount = () => add.evaluate(el => el.querySelector('svg').getAnimations({subtree:true}).length);
  check(await animationCount() === 0, 'idle icon is running animations');
  const pathCenters = () => add.evaluate(el => [...el.querySelectorAll('svg path')].map(path => {
    const r = path.getBoundingClientRect();
    return [r.x + r.width / 2, r.y + r.height / 2];
  }));
  const center = await add.evaluate(el => {
    const svg = el.querySelector('svg');
    const r = svg.getBoundingClientRect();
    const b = el.getBoundingClientRect();
    const box = svg.getBBox();
    const view = svg.viewBox.baseVal;
    // Accumulate rendered ink, not just the bounds: the two stars have different weights.
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 120;
    const ctx = canvas.getContext('2d');
    ctx.scale(canvas.width / view.width, canvas.height / view.height);
    for (const element of svg.querySelectorAll('path')) {
      const path = new Path2D(element.getAttribute('d'));
      const style = getComputedStyle(element);
      if (style.fill !== 'none') {
        ctx.globalAlpha = Number(style.opacity) * Number(style.fillOpacity);
        ctx.fill(path);
      }
      ctx.globalAlpha = Number(style.opacity);
      ctx.lineWidth = parseFloat(style.strokeWidth);
      ctx.lineCap = style.strokeLinecap;
      ctx.lineJoin = style.strokeLinejoin;
      ctx.stroke(path);
    }
    const {data} = ctx.getImageData(0, 0, canvas.width, canvas.height);
    let alpha = 0, x = 0, y = 0;
    for (let pixel = 0; pixel < canvas.width * canvas.height; pixel++) {
      const a = data[pixel * 4 + 3];
      x += a * (pixel % canvas.width + .5);
      y += a * (Math.floor(pixel / canvas.width) + .5);
      alpha += a;
    }
    return {
      placement: [r.x + r.width / 2 - b.x - b.width / 2, r.y + r.height / 2 - b.y - b.height / 2],
      bounds: [box.x + box.width / 2 - view.width / 2, box.y + box.height / 2 - view.height / 2],
      ink: [x / alpha * view.width / canvas.width - view.width / 2, y / alpha * view.height / canvas.height - view.height / 2],
    };
  });
  check(center.placement.every(offset => Math.abs(offset) < .2), 'svg is not centered in its button');
  check(center.bounds.every(offset => Math.abs(offset) < .2), 'the glyph outline is not centered in its viewBox');
  check(center.ink.every(offset => Math.abs(offset) < .38), `the visible ink is off-center: ${center.ink}`);
  const restingCenters = await pathCenters();
  const sleepUntilPulse = (iteration) => page.waitForFunction(minIteration => {
    const spark = document.querySelector('.add-ai-spark');
    const glint = document.querySelector('.add-ai-glint');
    const timing = spark.getAnimations()[0]?.effect.getComputedTiming();
    const a = new DOMMatrixReadOnly(getComputedStyle(spark).transform);
    const b = new DOMMatrixReadOnly(getComputedStyle(glint).transform);
    return timing?.currentIteration >= minIteration && Math.hypot(a.a, a.b) > 1.10 && Math.hypot(b.a, b.b) > 1.12;
  }, iteration, {timeout:4800});
  await add.hover();
  await sleepUntilPulse(0);
  const cycles = await add.evaluate(el => [...el.querySelectorAll('svg path')].map(path => {
    const effect = path.getAnimations()[0].effect;
    const timing = effect.getTiming();
    const frames = effect.getKeyframes();
    return {
      duration: timing.duration, loops: timing.iterations === Infinity,
      hold: frames.slice(1).reduce((total, frame, i) => frame.transform === frames[i].transform
        ? total + (frame.computedOffset - frames[i].computedOffset) * timing.duration : total, 0),
    };
  }));
  check(cycles.every(cycle => cycle.loops && cycle.hold === 0), `loop still contains a stationary segment: ${JSON.stringify(cycles)}`);
  const movingCenters = await pathCenters();
  check(movingCenters.every((point, index) => point.every((value, axis) => Math.abs(value - restingCenters[index][axis]) < .2)), 'star centers drift during the loop');
  await sleepUntilPulse(1);
  check(await page.locator('.add-ai-engine-tooltip').isVisible(), 'hover tooltip is missing');
  await add.evaluate(element => {
    const spark = element.querySelector('.add-ai-spark');
    window.__tylRelease = new Promise(resolve => {
      element.addEventListener('pointerleave', () => {
        const sample = () => {
          const m = new DOMMatrixReadOnly(getComputedStyle(spark).transform);
          return Math.hypot(m.a, m.b);
        };
        const before = sample();
        requestAnimationFrame(() => resolve({before, after:sample()}));
      }, {once:true,capture:true});
    });
  });
  await page.mouse.move(2, 2);
  const release = await page.evaluate(() => window.__tylRelease);
  check(release.before > 1.06 && release.after > 1.025, 'leaving hover snapped the sparkle to rest');
  await page.waitForFunction(() => !document.querySelector('.add-ai-spark').getAnimations().length);
  check(await animationCount() === 0 && await spark.evaluate(el => getComputedStyle(el).transform === 'none'), 'sparkle did not stop at rest');
  const tooltip = page.locator('.add-ai-engine-tooltip');
  await tooltip.waitFor({state:'hidden'});
  await add.focus();
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Tab');
  await tooltip.waitFor({state:'visible'});
  check(await animationCount() === 0, 'keyboard focus left a decorative loop running');

  const bing = control('启用: 必应');
  const engineSlide = await slide(bing, () => bing.press('Space'));
  assertSlide(engineSlide, -1);
  check(engineSlide.frames.some(frame => !frame.connected), 'the engine never moved out of the enabled list');
  await bing.waitFor({state:'detached'});
  check(await control('启用: 有道').isDisabled(), 'last engine lost its protection');
  check(await button('+ 必应').evaluate(el => document.activeElement === el), 'engine control did not retain keyboard focus after moving');

  await button('保存更改').click();
  const saved = await page.evaluate(() => window.__tylPreview.calls.find(call => call.command === 'save_settings')?.args.settings);
  check(saved && !('settings_motion' in saved) && !saved.engines.includes('bing'), 'save reintroduced the motion preference or lost the engine change');
  await button('网络').click();
  const network = await measurePage();
  return { passed:['motion-on-without-setting','switch-slide-and-color','keyboard-and-centering','centered-icon-and-steady-pivots','continuous-hover-and-release','keyboard-tooltip-no-loop','engine-switch-and-focus','save'], enableFrames, disableFrames, center, cycles, pages:{ general, translation, network } };
}
