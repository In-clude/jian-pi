import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const args = process.argv.slice(2);

// DSH 工作区会把产物标成 Low 完整性；Low 进程无法给自己或托管 gaiacpp 提级，
// 导致 gaiacpp 拉起的 Git Bash 启动失败。dev 启动前把 debug 输出目录设为 Medium，
// 让 cargo 之后新链接出的 jian-pi.exe 继承 Medium 标签。
if (process.platform === 'win32' && args[0] === 'dev') {
  const debugDir = join(root, 'src-tauri', 'target', 'debug');
  mkdirSync(debugDir, { recursive: true });
  const targets = [[debugDir, '(OI)(CI)M']];
  const debugExe = join(debugDir, 'jian-pi.exe');
  if (existsSync(debugExe)) targets.push([debugExe, 'M']);
  for (const [path, level] of targets) {
    const result = spawnSync('icacls.exe', [path, '/setintegritylevel', level], {
      stdio: 'inherit',
    });
    if (result.error || result.status !== 0) {
      console.warn(
        `[jianpi] 无法把 ${path} 设为 Medium 完整性，gaiacpp 的 bash 可能无法启动；` +
          '请在普通（非 Low 完整性）终端中重新运行。',
      );
    }
  }
}

const tauriCli = join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
if (!existsSync(tauriCli)) {
  throw new Error('Tauri CLI not found. Run npm install first.');
}
const result = spawnSync(process.execPath, [tauriCli, ...args], {
  cwd: root,
  stdio: 'inherit',
});
if (result.error) throw result.error;
process.exit(result.status ?? 1);
