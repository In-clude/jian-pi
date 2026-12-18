import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
process.chdir(root);

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { cwd: root, stdio: 'inherit', ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

if (process.platform !== 'win32') {
  throw new Error('Signed release builds are only configured for Windows.');
}

const tauriCli = join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
if (!existsSync(tauriCli)) {
  throw new Error('Tauri CLI not found. Run npm install first.');
}

run(process.execPath, [tauriCli, 'build', ...process.argv.slice(2)]);

const config = JSON.parse(readFileSync(join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'));
const standalone = join(root, 'src-tauri', 'target', 'release', 'jian-pi.exe');
const nsisDir = join(root, 'src-tauri', 'target', 'release', 'bundle', 'nsis');
const installerPrefix = `${config.productName}_${config.version}_`;
const installers = existsSync(nsisDir)
  ? readdirSync(nsisDir).filter((name) => name.startsWith(installerPrefix) && name.endsWith('-setup.exe'))
  : [];

if (!existsSync(standalone)) {
  throw new Error(`Standalone binary not found: ${standalone}`);
}
if (installers.length !== 1) {
  throw new Error(`Expected one ${installerPrefix}*-setup.exe in ${nsisDir}, found ${installers.length}.`);
}
const installer = join(nsisDir, installers[0]);

// Tauri restores the standalone binary to its unsigned form after bundling; sign that copy too.
run('powershell.exe', [
  '-NoProfile',
  '-NonInteractive',
  '-ExecutionPolicy',
  'Bypass',
  '-File',
  join(root, 'scripts', 'sign-windows.ps1'),
  standalone,
]);

const releaseDir = join(root, 'release');
mkdirSync(releaseDir, { recursive: true });
const releaseExe = join(releaseDir, 'jian-pi.exe');
const releaseInstaller = join(releaseDir, installers[0]);
copyFileSync(standalone, releaseExe);
copyFileSync(installer, releaseInstaller);

// 每次重建都会产生新文件；若文件被再次传递或下载，Windows 可能重新写入
// Zone.Identifier 并弹出“来自 Internet 的文件”警告。本地构建的产物主动解除锁定。
const psQuote = (value) => `'${value.replace(/'/g, "''")}'`;
const unblockPaths = [standalone, installer, releaseExe, releaseInstaller]
  .map(psQuote)
  .join(",");
run("powershell.exe", [
  "-NoProfile",
  "-NonInteractive",
  "-ExecutionPolicy",
  "Bypass",
  "-Command",
  `Unblock-File -LiteralPath ${unblockPaths} -ErrorAction Stop`,
]);

// DSH 等沙箱会把 workspace 内文件的强制完整性标签设为 Low，从那里启动的进程
// 也会继承 Low；Git Bash/MSYS2 的共享命名空间无法与普通用户进程共用。发布产物
// 设为普通用户所对应的 Medium，安装版和绿色版都能正常启动 gaiacpp 的 shell。
for (const file of [standalone, installer, releaseExe, releaseInstaller]) {
  run("icacls.exe", [file, "/setintegritylevel", "M"]);
}

const mib = (file) => (statSync(file).size / 1024 / 1024).toFixed(2);
console.log('Signed release artifacts are ready:');
console.log(`  ${releaseExe} (${mib(releaseExe)} MiB)`);
console.log(`  ${releaseInstaller} (${mib(releaseInstaller)} MiB)`);
