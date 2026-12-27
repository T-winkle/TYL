// Run against the settings preview; no external services are used.
async (page) => {
  await page.setViewportSize({width:960,height:740});
  const check = (ok, label) => { if (!ok) throw Error(label); };
  await page.getByRole('button',{name:'通用',exact:true}).click();
  check(await page.getByText('主题色',{exact:true}).isVisible(),'theme color label');
  check(await page.getByText('品牌配色',{exact:true}).count() === 0,'old palette label removed');
  await page.getByRole('button',{name:'取词',exact:true}).click();
  check(await page.getByRole('button',{name:'Alt+T',exact:true}).isVisible(),'default hotkey title case');
  const shortcut = page.getByRole('radio', {name:'快捷键翻译', exact:true});
  const automatic = page.getByRole('radio', {name:'划词自动翻译', exact:true});
  check(await shortcut.getAttribute('aria-checked') === 'true', 'existing settings default to shortcut mode');
  await automatic.click();
  check(await shortcut.getAttribute('aria-checked') === 'false', 'triggers are mutually exclusive');
  check(await page.getByText('触发组合键', {exact:true}).count() === 0, 'shortcut recorder hidden in automatic mode');
  const button = name => page.getByRole('button', {name, exact:true});
  await button('添加应用').click();
  await button('移除 Code').waitFor();
  await button('添加应用').click();
  check(await button('移除 Code').count() === 1, 'duplicate application in exclusion list');
  await button('移除 Code').click();
  check(await button('移除 Code').count() === 0, 'application was not removed');
  await button('添加应用').click();
  await button('保存更改').click();
  await page.waitForFunction(() => window.__tylPreview.calls.some(({command,args}) =>
    command === 'save_settings' && args.settings.trigger_mode === 'automatic' && args.settings.hotkey === 'alt+t' &&
    args.settings.excluded_apps.length === 1 && args.settings.excluded_apps[0].id === 'code'));
  await page.evaluate(() => window.__tylPreview.emit('tyl://trigger-mode', 'hotkey'));
  await page.getByText('触发组合键', {exact:true}).waitFor();
  check(await button('添加应用').count() === 0, 'application exclusions leaked into hotkey mode');
  await button('网络').click();
  await button('手动').click();
  const address = page.getByPlaceholder('http://127.0.0.1:7890');
  for (const invalid of ['socks5://localhost:1234', 'http://[']) {
    await address.fill(invalid);
    await button('保存更改').click();
    await page.getByRole('alert').getByText(/手动代理地址无效/).waitFor();
  }
  const saves = () => page.evaluate(() => window.__tylPreview.calls.filter(c => c.command === 'save_settings'));
  check((await saves()).length === 1, 'saved invalid manual proxy');
  await address.fill('https://localhost:8080');
  await button('保存更改').click();
  check((await saves()).at(-1).args.settings.proxy.url === 'https://localhost:8080', 'valid HTTPS proxy was refused');
  await page.getByRole('button',{name:'通用',exact:true}).click();
  const select = page.getByLabel('日志等级');
  await select.scrollIntoViewIfNeeded();
  const geometry = await page.locator('.log-level-wrap').evaluate((wrap) => {
    const select = wrap.querySelector('select');
    const icon = wrap.querySelector('.log-level-chevron');
    const wr = wrap.getBoundingClientRect();
    const ir = icon.getBoundingClientRect();
    const style = getComputedStyle(select);
    return {rightGap:wr.right-ir.right,appearance:style.appearance,paddingRight:parseFloat(style.paddingRight)};
  });
  check(geometry.rightGap >= 9 && geometry.rightGap <= 13,'select icon inset');
  check(geometry.appearance === 'none' && geometry.paddingRight >= 34,'custom select arrow spacing');
  await page.screenshot({path:'output/playwright/settings-theme-hotkey-select.png'});
  return {passed:['theme-color-label','default-alt-t','exclusive-trigger-modes','excluded-apps','proxy-validation','tray-mode-sync','modifier-title-case','select-arrow-inset']};
}
