// Run with playwright-cli against the settings preview. Uses only mocked IPC.
async (page) => {
  const base = new URL(page.url());
  const button = name => page.getByRole('button', {name, exact:true});
  const check = (condition, message) => { if (!condition) throw Error(message); };
  await page.goto(new URL('/preview.html?page=settings&lang=zh-CN', base).href);
  await button('翻译').waitFor();

  await page.evaluate(() => {
    const ipc = window.__TAURI_INTERNALS__;
    const invoke = ipc.invoke;
    let pickerCalls = 0;
    ipc.invoke = async (command, args, options) => {
      if (command === 'choose_local_dictionary') {
        if (pickerCalls++ === 0) throw 'MDX lookup check failed: limit exceeded for locator_bytes';
        return {title:'测试词库', path:'/fixtures/dict.mdx', audio_files:['/fixtures/dict.mdd']};
      }
      if (command === 'choose_dictionary_audio') return ['/fixtures/voice.1.mdd', '/fixtures/voice.2.mdd'];
      return invoke(command, args, options);
    };
  });
  await button('翻译').click();
  await page.getByLabel('词典数据源').selectOption('local');
  await button('选择 MDX').click();
  await page.getByText('MDX lookup check failed: limit exceeded for locator_bytes', {exact:true}).waitFor();
  await page.getByText('尚未选择词库', {exact:true}).waitFor();
  await button('选择 MDX').click();
  await page.getByText('测试词库', {exact:true}).waitFor();
  await page.getByText('已关联 1 个 MDD 文件', {exact:true}).waitFor();
  await button('选择 MDD').click();
  await page.getByText('已关联 2 个 MDD 文件', {exact:true}).waitFor();
  await button('保存更改').click();
  const saved = await page.evaluate(() =>
    window.__tylPreview.calls.find(call => call.command === 'save_settings')?.args.settings.dictionary);
  check(saved.provider === 'local' && saved.local.audio_files.length === 2, 'local dictionary configuration did not save');

  await page.goto(new URL('/preview.html?case=dict&lang=zh-CN', base).href);
  await page.getByRole('tab', {name:'词典释义', exact:true}).waitFor();
  const present = (request_id, phase, entry) => page.evaluate(async ({request_id, phase, entry}) => {
    await window.__tylPreview.emit('tyl://captured', {
      request_id, translation_revision:0, text:entry?.local?.selected_form ?? 'garden', source:{kind:'uia'}, elapsed_ms:0,
      engines:['bing'], result_display:'tabs', is_word:true, dictionary:true, language:'zh-CN',
    });
    await window.__tylPreview.emit('tyl://translate', {
      request_id, translation_revision:0, service:'dict', phase, text:JSON.stringify(entry),
    });
  }, {request_id, phase, entry});
  const entry = {
    word:'garden', phonetic_uk:null, phonetic_us:null,
    senses:[{pos:'n.', definitions:['花园 <script>']}],
    local:{title:'测试词库', examples:['The garden is quiet.'], recordings:[{accent:'local',key:'garden.wav'}]},
  };
  await page.evaluate(() => {
    const ipc = window.__TAURI_INTERNALS__;
    const invoke = ipc.invoke;
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = async function () {
      await play.call(this);
      window.__tylTestAudioPlayed = true;
    };
    ipc.invoke = async (command, args, options) => {
      if (command === 'local_pronunciation_audio') {
        window.__tylPreview.calls.push({command,args});
        if (args.request_id === 100) {
          return {mime:'audio/wav', bytes:[82,73,70,70,38,0,0,0,87,65,86,69,102,109,116,32,
            16,0,0,0,1,0,1,0,64,31,0,0,128,62,0,0,2,0,16,0,100,97,116,97,2,0,0,0,0,0]};
        }
        throw Error('fixture: missing recording');
      }
      return invoke(command, args, options);
    };
  });
  await present(100, 'local_dict', entry);
  await page.getByText('花园 <script>', {exact:true}).waitFor();
  await page.getByText('The garden is quiet.', {exact:true}).waitFor();
  await button('播放词典发音').click();
  await page.waitForFunction(() => window.__tylTestAudioPlayed);
  await present(101, 'local_dict', {...entry, local:{...entry.local, selected_form:'gardens'}});
  await page.locator('.dict-local-source').filter({hasText:'选词 gardens'}).waitFor();
  check(await page.locator('.dict-word').textContent() === 'garden', 'inflected form replaced the headword');
  await button('播放词典发音').click();
  await button('系统朗读').click();
  await present(102, 'local_missing');
  await page.getByText('这部词库未收录该词。', {exact:true}).waitFor();
  const calls = await page.evaluate(() => window.__tylPreview.calls);
  check(calls.some(call => call.command === 'local_pronunciation_audio'
    && call.args.request_id === 100 && call.args.key === 'garden.wav'), 'audio was not requested for the active local entry');
  check(calls.some(call => call.command === 'speak' && call.args.text === 'garden'), 'system speech fallback is missing');
  check(!calls.some(call => ['pronunciation_audio','translate_one'].includes(call.command)), 'local lookup issued a network request');
  await page.getByRole('tab', {name:'引擎译文', exact:true}).click();
  await page.waitForFunction(() => window.__tylPreview.calls.some(call => call.command === 'translate_one'));
  return {passed:['import-error','import-and-persist','local-definition-and-example','inflected-form','local-audio','system-speech','offline-miss','explicit-online-translation']};
}
