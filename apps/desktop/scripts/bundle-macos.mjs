// Walk the original load commands before changing each copy. The same library
// can be reached through several Homebrew symlinks or through a dependency cycle.
import { execFileSync } from 'node:child_process'
import { chmodSync, copyFileSync, existsSync, realpathSync } from 'node:fs'
import { basename, dirname, join, resolve } from 'node:path'

const contents = resolve(process.argv[2])
const main = join(contents, 'MacOS/strimi')
const frameworks = join(contents, 'Frameworks')
const search = '@executable_path/../Frameworks'
const seen = new Map()
const system = path => path.startsWith('/System/Library/') || path.startsWith('/usr/lib/')
const inspect = (flag, file) => execFileSync('otool', [flag, file], { encoding: 'utf8' })
const dependencies = file => inspect('-L', file).trimEnd().split('\n').slice(1).map(line => {
  const match = /^\s+(.+?) \(compatibility version /.exec(line)
  if (!match) throw new Error('Unreadable dependency in ' + file + ': ' + line)
  return match[1]
})
function rpaths(file) {
  const load = inspect('-l', file)
  return Array.from(load.matchAll(/cmd LC_RPATH\s+cmdsize \d+\s+path (.+?) \(offset \d+\)/g), m => m[1])
}

function expand(path, loader) {
  return path.replace(/^@loader_path(?=\/|$)/, () => dirname(loader))
    .replace(/^@executable_path(?=\/|$)/, () => dirname(main))
}

let sdk
function sourceOf(ref, loader, paths) {
  const candidates = ref.startsWith('@rpath/')
    ? paths.map(path => join(path, ref.slice(7)))
    : [expand(ref, loader)]
  for (const candidate of candidates) {
    if (!candidate.startsWith('/')) continue
    if (existsSync(candidate)) return realpathSync(candidate)
    // For a system rpath, check the SDK stub before assuming a missing file
    // is in the dyld shared cache. Later rpaths may contain the real library.
    if (system(candidate)) {
      sdk ??= execFileSync('xcrun', ['--sdk', 'macosx', '--show-sdk-path'], { encoding: 'utf8' }).trim()
      if (sdk && existsSync(join(sdk, candidate.replace(/\.dylib$/, '.tbd')))) return candidate
    }
  }
  throw new Error('Cannot resolve ' + ref + ' from ' + loader)
}

function bundle(source, target, inherited) {
  const executable = target === main
  const local = rpaths(target)
  const paths = local.filter(path => path !== search).map(path => expand(path, source)).concat(inherited)
  const changes = []
  const refs = dependencies(target)
  if (!executable) {
    // LC_ID_DYLIB is the first line in otool -L for a dylib.
    if (!refs.shift()) throw new Error('Missing install name: ' + source)
    changes.push('-id', '@rpath/' + basename(target))
  }
  for (const path of new Set(local)) {
    if (!system(path) && path !== search) changes.push('-delete_rpath', path)
  }
  if (executable && !local.includes(search)) changes.push('-add_rpath', search)
  for (const ref of new Set(refs)) {
    if (system(ref)) continue
    const name = basename(ref)
    if (!/^[A-Za-z0-9_+.-]+\.dylib$/.test(name)) throw new Error('Unsupported dependency: ' + ref)
    const original = sourceOf(ref, source, paths)
    if (system(original)) {
      changes.push('-change', ref, original)
      continue
    }
    if (seen.has(name) && seen.get(name) !== original) throw new Error('Conflicting libraries: ' + name)
    if (!seen.has(name)) {
      seen.set(name, original)
      const copy = join(frameworks, name)
      copyFileSync(original, copy)
      chmodSync(copy, 0o755)
      bundle(original, copy, paths)
      console.log(name)
    }
    const replacement = (executable ? search : '@loader_path') + '/' + name
    if (ref !== replacement) changes.push('-change', ref, replacement)
  }
  if (changes.length) execFileSync('install_name_tool', [...changes, target])
}

bundle(main, main, ['/opt/homebrew/lib', '/usr/local/lib'])
if (!seen.has('libmpv.2.dylib')) throw new Error('Missing libmpv.2.dylib in the desktop dependency graph')
if (!rpaths(main).includes(search)) throw new Error('Missing Frameworks search path')
for (const file of [main, ...Array.from(seen.keys(), name => join(frameworks, name))]) {
  if (rpaths(file).some(path => !system(path) && path !== search)) throw new Error('External search path: ' + file)
  const refs = dependencies(file)
  if (!refs.length) throw new Error('No load commands in ' + file)
  if (file !== main && refs.shift() !== '@rpath/' + basename(file)) throw new Error('Bad library ID: ' + file)
  for (const ref of refs) {
    const prefix = file === main ? search : '@loader_path'
    if (!system(ref) && !(ref === prefix + '/' + basename(ref) && seen.has(basename(ref)))) {
      throw new Error('Unbundled library in ' + file + ': ' + ref)
    }
  }
}
