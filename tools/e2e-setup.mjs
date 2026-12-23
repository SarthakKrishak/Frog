// Installs, reinstalls and removes Frog inside a throwaway folder and registry key.
// Usage: node tools/e2e-setup.mjs [path to frog.exe]
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { check, equal, exe, finish, folder, remove, sleep, until } from './harness.mjs';

// A build from before the installer would ignore these switches and open the real profile.
if (!readFileSync(exe).includes('FROG_SETUP_ROOT')) { console.log(`${exe} has no installer in it. Build first.`); process.exit(1); }

const root = folder();
const env = { ...process.env, FROG_SETUP_ROOT: root };
const run = (file, ...args) => spawnSync(file, [...args, '--quiet'], { env, timeout: 30000 }).status;
const reg = key => { try { return execFileSync('reg', ['query', `HKCU\\Software\\FrogSetupTest\\Software\\${key}`, '/s'], { stdio: 'pipe' }).toString(); } catch { return ''; } };
const installed = join(root, 'Programs/Frog/frog.exe');
const links = [join(root, 'Start/Frog.lnk'), join(root, 'Desktop/Frog.lnk')];
const UNINSTALL = 'Microsoft\\Windows\\CurrentVersion\\Uninstall\\Frog';

await check('installs', () => {
  equal(run(exe, '--install'), 0);
  if (!existsSync(installed) || !links.every(existsSync)) throw new Error('files missing');
  if (!reg(UNINSTALL).includes('--uninstall')) throw new Error('no uninstall entry');
  if (!reg('Clients\\StartMenuInternet\\Frog').includes('FrogHTML')) throw new Error('not offered as a browser');
});
await check('installs over an older copy', () => {
  equal(run(exe, '--install'), 0);
  equal(existsSync(join(root, 'Programs/Frog/frog.old.exe')), false);
});
await check("won't remove itself while it's open", async () => {
  const profile = folder();
  const frog = spawn(installed, [`--profile-dir=${profile}`], { stdio: 'ignore' });
  await sleep(3000);
  equal(run(installed, '--uninstall'), 1);
  equal(existsSync(installed) && links.every(existsSync), true);
  frog.kill();
  await sleep(1000);
  await remove(profile);
});
await check('removes itself and keeps the data', async () => {
  mkdirSync(join(root, 'Data'));
  writeFileSync(join(root, 'Data/history.db'), 'x');
  equal(run(installed, '--uninstall'), 0);
  equal(links.some(existsSync), false);
  equal(reg(UNINSTALL) + reg('Clients\\StartMenuInternet\\Frog') + reg('Classes\\FrogHTML'), '');
  await until('program gone', async () => !existsSync(join(root, 'Programs/Frog')));
  equal(existsSync(join(root, 'Data/history.db')), true);
});
try { execFileSync('reg', ['delete', 'HKCU\\Software\\FrogSetupTest', '/f'], { stdio: 'pipe' }); } catch {}
await remove(root);
finish();
