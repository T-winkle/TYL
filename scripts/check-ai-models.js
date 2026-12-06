// Run with playwright-cli on the settings preview. All requests use mocked IPC.
async (page) => {
  const base = new URL(page.url());
  const check = (ok, description) => { if (!ok) throw Error(description); };
  const button = name => page.getByRole('button', {name, exact:true});
  const input = name => page.getByLabel(name, {exact:true});
  const enabled = name => page.getByRole('switch', {name:`启用: ${name}`, exact:true});
  const edit = name => button(`编辑引擎: ${name}`).click();
  const remove = name => button(`删除引擎: ${name}`);
  const globalSave = button('保存更改');
  const dialog = page.getByRole('dialog');
  const payloads = (command) => page.evaluate((name) =>
    window.__tylPreview.calls.filter(call => call.command === name).map(call => call.args), command);
  const saveModel = async () => {
    await button('保存引擎').click();
    await dialog.waitFor({state:'hidden'});
  };
  await page.setViewportSize({width:760,height:420});
  await page.emulateMedia({reducedMotion:'no-preference'});
  check(await button('AI 引擎').count() === 0, 'duplicate AI navigation is still present');
  await button('翻译').click();
  const add = button('添加 AI 引擎');
  const tooltip = page.locator('.add-ai-engine-tooltip');
  await page.mouse.move(2, 2);
  await add.scrollIntoViewIfNeeded();
  const buttonState = () => add.evaluate(el => {
    const rect = el.getBoundingClientRect();
    const section = el.closest('.engine-group');
    return {
      width: rect.width, right: rect.right,
      iconX: el.querySelector('svg').getBoundingClientRect().x,
      listOffset: section.querySelector('.engine-list').getBoundingClientRect().top - section.getBoundingClientRect().top,
    };
  });
  const closeEnough = (a, b) => Math.abs(a - b) < .1;
  const resting = await buttonState();
  check(closeEnough(resting.width, 34) && await tooltip.isHidden(), 'add button is not a standalone icon at rest');
  await add.hover();
  await tooltip.waitFor({state:'visible'});
  const hovered = await buttonState();
  check(await tooltip.isVisible() && (await tooltip.textContent()) === '添加 AI 引擎', 'hover did not show the tooltip');
  check(closeEnough(hovered.width, resting.width), 'hover expanded the button');
  check(closeEnough(hovered.right, resting.right) && closeEnough(hovered.iconX, resting.iconX) && closeEnough(hovered.listOffset, resting.listOffset), 'hover moved the icon or surrounding layout');
  await page.mouse.move(2, 2);
  await tooltip.waitFor({state:'hidden'});
  await add.focus();
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Tab');
  check(await add.evaluate(el => el.matches(':focus-visible')), 'add button is not reachable by keyboard');
  check(await tooltip.isVisible(), 'keyboard focus did not show the tooltip');
  await page.keyboard.press('Enter');
  await dialog.waitFor();
  const footer = await dialog.locator('.model-footer').boundingBox();
  check(footer.y + footer.height <= 420, 'model footer clipped in a short window');
  const body = await dialog.locator('.model-body').evaluate(el => ({ scroll: el.scrollHeight, viewport: el.clientHeight }));
  check(body.scroll <= body.viewport + 1, 'default model form should fit in a 420px window');
  await button('保存引擎').click();
  check(await input('模型 ID').getAttribute('aria-invalid') === 'true', 'missing model ID did not validate');
  check(await input('API Key').getAttribute('aria-invalid') === 'true', 'missing key did not validate');
  check((await payloads('update_ai_model')).length === 0, 'invalid settings reached the backend');
  await input('显示名称').fill('直译模型');
  await input('模型 ID').fill('shared-model');
  await input('Base URL').fill('ftp://example.invalid');
  await input('API Key').fill('fixture-key-a');
  check(await input('Base URL').getAttribute('aria-invalid') === 'true', 'invalid URL was not flagged');
  await input('Base URL').fill('https://example.invalid/v1');
  await saveModel();
  check(await enabled('直译模型').isChecked(), 'newly saved model is not enabled automatically');
  check(await globalSave.isDisabled(), 'saving a new engine alone required a global save');
  check((await payloads('save_settings')).length === 0, 'model save submitted the global settings');
  check((await payloads('test_llm')).length === 0, 'model save tested a paid endpoint');
  await page.getByRole('button', {name:/纵向列表/}).click();
  await button('添加 AI 引擎').click();
  await input('显示名称').fill('润色模型');
  await input('模型 ID').fill('shared-model');
  await input('Base URL').fill('https://example.invalid/v2');
  await input('API Key').fill('fixture-key-b');
  await button('测试连接').click();
  await dialog.locator('.connection-result').filter({hasText:'连接成功'}).waitFor();
  await input('显示名称').fill('中文润色');
  check((await dialog.locator('.connection-result').textContent()).includes('连接成功'), 'renaming invalidated the connection test');
  const tested = (await payloads('test_llm')).at(-1).config;
  check(tested.api_key === 'fixture-key-b' && tested.base_url === 'https://example.invalid/v2', 'test used the wrong profile');
  check((await payloads('update_ai_model')).length === 1, 'testing a connection saved it');
  await saveModel();
  check(await globalSave.isEnabled(), 'saving an engine cleared the pending layout change');
  const edits = (await payloads('update_ai_model')).map(call => call.edit);
  const firstId = edits[0].model.id;
  const secondId = edits[1].model.id;
  check(firstId !== secondId, 'same provider model ID collided');
  check(await enabled('中文润色').isChecked(), 'second model is not enabled automatically');
  await page.locator('.engine-item').filter({hasText:'中文润色'}).getByTitle('上移').click();
  await globalSave.click();
  const saved = (await payloads('save_settings')).at(-1).settings;
  check(saved.result_display === 'stacked' && saved.engines.includes(firstId) && saved.engines.includes(secondId), 'layout or enabled models did not persist');
  check(!('llm_models' in saved), 'global save submitted profile fields or keys');
  check(saved.engines.indexOf(secondId) < saved.engines.indexOf(firstId), 'model could not be reordered among engines');
  await edit('直译模型');
  check(await input('API Key').inputValue() === 'fixture-key-a', 'first model lost its own key');
  await input('显示名称').fill('改名未保存');
  await button('取消').click();
  await edit('直译模型');
  check(await input('显示名称').inputValue() === '直译模型', 'cancel committed draft changes');
  await button('取消').click();
  check(await globalSave.isDisabled(), 'editing without saving changed the global draft');
  await remove('中文润色').click();
  await button('取消').click();
  check(await enabled('中文润色').isChecked(), 'cancel deleted the enabled model');
  await page.locator('.engine-item').filter({hasText:'直译模型'}).getByTitle('上移').click();
  await page.locator('.engine-item').filter({hasText:'直译模型'}).getByTitle('上移').click();
  await remove('中文润色').click();
  await button('确认删除').click();
  await dialog.waitFor({state:'hidden'});
  check(await button('编辑引擎: 中文润色').count() === 0, 'removed model is still listed');
  check((await payloads('update_ai_model')).at(-1).edit.id === secondId, 'removed the wrong model');
  check(await globalSave.isEnabled(), 'deletion saved or reset the unrelated draft order');
  check(await page.locator('.engine-list').first().locator('.engine-item').nth(1).getByText('直译模型',{exact:true}).isVisible(), 'deletion reordered another engine');
  // An unrelated draft change survives both save scopes.
  await page.getByRole('button',{name:/横向标签/}).click();
  await enabled('必应').click();
  await enabled('有道').click();
  await enabled('必应').waitFor({state:'hidden'});
  await enabled('有道').waitFor({state:'hidden'});
  check(await enabled('必应').count() + await enabled('有道').count() === 0, 'disabled built-in engines stayed in the active list');
  check(await remove('直译模型').isDisabled(), 'only enabled engine in draft can be deleted');
  await globalSave.click();
  check(await remove('直译模型').isDisabled(), 'only persisted engine can be deleted');
  check(JSON.stringify((await payloads('save_settings')).at(-1).settings.engines) === JSON.stringify([firstId]), 'deleted model returned on global save');
  await remove('AI').click();
  await button('确认删除').click();
  await dialog.waitFor({state:'hidden'});
  check(await globalSave.isDisabled(), 'deleting a disabled model dirtied global settings');

  await page.goto(new URL('/preview.html?case=short&compareAi=true', base).href);
  const tab = name => page.getByRole('tab', {name, exact:true});
  const result = page.getByRole('tabpanel').locator('.result-text');
  await tab('直译模型').click();
  await result.filter({hasText:'直译模型：准确传达原文。'}).waitFor();
  await tab('润色模型').click();
  await result.filter({hasText:'润色模型：用自然的中文表达原意。'}).waitFor();
  await tab('直译模型').click();
  check((await result.textContent()).startsWith('直译模型'), 'first profile cache overwritten');
  const requests = await page.evaluate(() => window.__tylPreview.calls.filter(call => call.command === 'translate_one').map(call => call.args.engine));
  check(JSON.stringify(requests) === '["llm:fixture-a","llm:fixture-b"]', 'tabs are not loaded on demand once per ID');

  await page.goto(new URL('/preview.html?case=stacked&compareAi=true&theme=dark', base).href);
  for (const [name, text] of [['直译模型', '准确传达原文'], ['润色模型', '用自然的中文表达原意']]) {
    const card = page.locator('.result-card').filter({has: page.locator('.engine-name', {hasText:name})});
    await card.locator('.result-text').filter({hasText:text}).waitFor();
    check((await card.locator('.engine-name').textContent()) === name, 'stacked result label was incorrect');
  }
  return {passed:['one-entry','fixed-size-hover','hover-tooltip','keyboard-tooltip','short-dialog','local-validation','auto-enable','no-extra-save','separate-saves','per-model-auth-and-test','distinct-IDs','reorder','cancel','delete-icon','last-engine-protection','lazy-tabs','stacked-comparison']};
}
