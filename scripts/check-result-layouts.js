// Run with playwright-cli against the local preview. No real providers or links are opened.
async (page) => {
  const root = new URL(page.url());
  const check = (condition, reason) => { if (!condition) throw Error(reason); };
  const button = name => page.getByRole('button', {name,exact:true});
  const tab = name => page.getByRole('tab', {name,exact:true});
  const calls = command => page.evaluate(name => window.__tylPreview.calls.filter(call => call.command === name).map(call => call.args), command);
  const eager = id => page.evaluate(requestId => window.__tylPreview.eager.filter(call => !requestId || call.request_id === requestId).map(call => call.engine), id);
  const capture = args => page.evaluate(options => window.__tylPreview.capture(options), args);
  const open = query => page.goto(new URL(`/preview.html?${query}`, root).href);
  const close = async () => {
    await button('关闭').click();
    await page.locator('.popup').waitFor({state:'hidden'});
  };
  const hasEngines = (actual, expected) => JSON.stringify(actual) === JSON.stringify(expected);

  await page.setViewportSize({width:760,height:600});
  await button('通用').waitFor();
  check(hasEngines((await page.locator('.nav .nav-items button').allTextContents()).map(label => label.trim()),
    ['通用','取词','翻译','网络','关于']), 'settings navigation order or grouping changed');
  const footer = page.locator('.nav-footer');
  check(await footer.getByText('阅读，不止一种语言').isVisible(), 'sidebar footer copy is missing');
  check(await footer.evaluate(el => {
    const style = getComputedStyle(el);
    return style.borderTopStyle === 'solid' && parseFloat(style.borderTopWidth) > 0;
  }), 'sidebar footer separator is missing');
  check(await page.getByText('触发组合键', {exact:true}).count() === 0, 'shortcut still lives in General');
  await button('取词').click();
  check(await button('Alt+T').isVisible(), 'shortcut moved without its current value');
  check(await page.getByRole('switch', {name:'显示选中原文',exact:true}).isVisible(), 'capture control is missing');
  check(await page.getByText('主题色', {exact:true}).count() === 0, 'appearance controls leaked into Capture');
  await button('关于').click();
  check(await button('关于').getAttribute('aria-current') === 'page', 'About is not the active page');
  const version = await page.locator('.about-version strong').textContent();
  check(/^\d+\.\d+\.\d+/.test(version), 'About did not display the actual app version');
  check(await page.locator('.nav-footer small').textContent() === `TYL · ${version}`, 'sidebar footer version is incorrect');
  check(await button('保存更改').count() === 0, 'About is not a settings form');
  await page.getByRole('button', {name:/项目地址/}).click();
  await page.getByRole('button', {name:/发行记录/}).click();
  await page.getByRole('button', {name:/GitHub Star/}).click();
  check(hasEngines((await calls('open_project_page')).map(call => call.page), ['repository','releases','repository']), 'About links did not request the correct project pages');

  await button('翻译').click();
  const horizontal = page.getByRole('button', {name:/横向标签/});
  const vertical = page.getByRole('button', {name:/纵向列表/});
  const remember = page.getByRole('switch', {name:'记住上次引擎',exact:true});
  check(await horizontal.getAttribute('aria-pressed') === 'true' && !(await remember.isChecked()), 'horizontal defaults changed');
  await remember.click();
  await vertical.click();
  check(await remember.count() === 0, 'horizontal preference leaked into vertical mode');
  check(await button('并行请求').getAttribute('aria-pressed') === 'true', 'existing vertical config no longer defaults to parallel');
  await button('按需请求').click();
  await horizontal.click();
  check(await remember.isChecked() && await button('按需请求').count() === 0, 'mode settings are not independent');
  await vertical.click();
  check(await button('按需请求').getAttribute('aria-pressed') === 'true', 'switching modes lost the vertical option');
  await button('保存更改').click();
  const [saved] = await calls('save_settings');
  check(saved?.settings.result_display === 'stacked' && saved.settings.remember_last_engine === true
    && saved.settings.stacked_request === 'on_demand', 'display preferences did not save together');

  await page.setViewportSize({width:560,height:420});
  await open('case=short&rememberLast=true&compareAi=true&allEngines=true');
  await tab('必应').waitFor();
  check(await tab('必应').getAttribute('aria-selected') === 'true', 'first capture did not start on the primary engine');
  await tab('润色模型').click();
  await page.getByText('润色模型：用自然的中文表达原意。').waitFor();
  await close();
  const reopened = await capture();
  check(await tab('润色模型').getAttribute('aria-selected') === 'true', 'last viewed engine was not restored');
  check(hasEngines(await eager(reopened), ['llm:fixture-b']), 'restoring the last tab also requested the primary engine');
  await page.waitForFunction(() => {
    const strip = document.querySelector('.engine-tabs');
    const selected = strip?.querySelector('[aria-selected="true"]');
    return selected && strip.getBoundingClientRect().right + 1 >= selected.getBoundingClientRect().right;
  });
  check(await page.locator('.engine-tabs button').first().getAttribute('data-engine') === 'bing', 'restoring a tab changed the configured order');
  await close();
  const word = await capture({word:true});
  await page.getByText('仔细考虑；斟酌；思考').waitFor();
  check((await eager(word)).length === 0, 'remembered engine bypassed the dictionary');
  await tab('引擎译文').click();
  await page.getByText('润色模型：用自然的中文表达原意。').waitFor();
  check(await tab('润色模型').getAttribute('aria-selected') === 'true', 'switching from dictionary lost the remembered engine');
  await close();
  const unavailable = await capture({enabled:['bing','youdao']});
  check(hasEngines(await eager(unavailable), ['bing']) && await tab('必应').getAttribute('aria-selected') === 'true', 'disabled remembered engine did not fall back to the primary');

  await open('case=on-demand&compareAi=true');
  const card = id => page.locator(`.result-card[data-engine="${id}"]`);
  const opener = id => card(id).locator('.result-toggle');
  const openCards = () => page.locator('.result-card .result-body').count();
  await card('bing').locator('.result-body').waitFor();
  check(await openCards() === 1 && hasEngines(await eager(), ['bing']), 'vertical on demand was not initially limited to one engine');
  check(await card('llm:fixture-a').getByText('未请求').isVisible(), 'idle engines are not identifiable');
  await opener('youdao').click();
  await card('youdao').getByText('这是切换标签后按需请求的译文。').waitFor();
  check(await openCards() === 1 && await opener('bing').getAttribute('aria-expanded') === 'false', 'opening another engine did not fold the previous one');
  check(hasEngines((await calls('translate_one')).map(call => call.engine), ['youdao']), 'opening one card requested other engines');
  await opener('bing').click();
  await opener('youdao').click();
  check((await calls('translate_one')).length === 1, 'reopening loaded cards made duplicate requests');
  await page.keyboard.press('Control+c');
  check((await calls('copy_translation')).at(-1)?.text === '这是切换标签后按需请求的译文。', 'copy shortcut should copy only the open card in on-demand mode');
  await page.locator('.language-direction').click();
  await button('交换源语言与目标语言').click();
  const next = (await calls('translate_one')).filter(call => call.translation_revision === 1);
  check(hasEngines(next.map(call => call.engine), ['youdao']), 'changing the target language requested hidden engines');
  check(await opener('youdao').getAttribute('aria-expanded') === 'true', 'changing language did not keep the open engine');

  await open('case=stacked&compareAi=true');
  await card('llm:fixture-b').locator('.result-body').waitFor();
  check(await openCards() === 4 && (await eager()).length === 4, 'parallel mode no longer requests and opens every engine');
  return {passed:['nav-order-and-footer','capture-page','about-links','independent-saved-options','remembered-and-visible-tab','dictionary-first','fallback-if-disabled','on-demand-single-card','cached-reopen','copy-current','on-demand-language-change','parallel-stack']};
}
