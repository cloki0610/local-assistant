const { _android } = require('playwright-core');
const { execSync } = require('child_process');
const pkg = 'dev.localassistant.mobile';
const sh = c => { try { return execSync('adb shell ' + JSON.stringify(c), { timeout: 60000 }).toString().trim(); } catch (e) { return 'ERR ' + e.message; } };
const wait = ms => new Promise(r => setTimeout(r, ms));
let device, page, n = 0;
const shot = async name => { execSync(`adb exec-out screencap -p > out/${String(++n).padStart(2, '0')}-${name}.png`); console.log(new Date().toISOString().slice(11, 19), 'shot', name); };
const open = async () => {
  sh(`am start -W -n ${pkg}/.MainActivity`); await wait(4000);
  const view = await device.webView({ pkg }); page = await view.page(); page.setDefaultTimeout(20000);
  page.on('console', m => console.log('console', m.text())); page.on('pageerror', e => console.log('pageerror', e.message));
};
const tap = async (text, opt = {}) => { await page.getByRole(opt.role || 'button', { name: text, exact: !!opt.exact }).first().click(); await wait(opt.wait || 800); };
const text = () => page.evaluate(() => document.body.innerText.replace(/\n+/g, ' | '));
const dm = () => sh('dumpsys activity service com.android.providers.downloads 2>/dev/null | head -5; content query --uri content://downloads/all_downloads 2>&1 | head -5 | cut -c1-900');
const files = () => sh(`ls -la /sdcard/Android/data/${pkg}/files/models`);
const step = async (name, f) => { try { await f(); await shot(name); console.log('OK', name); } catch (e) { console.log('FAIL', name, e.message.split('\n')[0]); try { console.log(await text()); } catch {} await shot('FAIL-' + name); } };
(async () => {
  [device] = await _android.devices();
  sh('cmd uimode night no');
  await open();
  await step('welcome', async () => console.log(await text()));
  const toggle = async v => { sh('cmd statusbar expand-notifications'); await wait(1500); sh('cmd uimode night ' + v); await wait(1500); sh('cmd statusbar collapse'); await wait(2500); console.log(await page.evaluate(() => document.documentElement.dataset.theme)); };
  await step('dark-live', async () => { await toggle('yes'); });
  await step('dark-restarted', async () => { sh(`am force-stop ${pkg}`); await open(); await wait(5000); });
  await step('light-live', async () => { await toggle('no'); });
  console.log(sh(`dumpsys meminfo ${pkg} | head -30`));
  process.exit(0);
})().catch(e => { console.log('CRASH', e); process.exit(1); });
