import { execFileSync } from 'node:child_process'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const args = new Set(process.argv.slice(2))
const tsOnly = args.has('--ts')
const rustOnly = args.has('--rust')

if (!tsOnly) {
  execFileSync('cargo', ['build', '--release', '--manifest-path', resolve(root, 'crates/ptc-kit/Cargo.toml')], {
    cwd: root,
    stdio: 'inherit',
  })
}
if (!rustOnly) {
  execFileSync('pnpm', ['exec', 'tsrs', '-p', 'tsconfig.json'], {
    cwd: root,
    stdio: 'inherit',
  })
}
