export type Kind = 'image' | 'text' | 'video' | 'other'
export type Mode = 'exact' | 'similar'
export type ScanAction = 'pause' | 'resume' | 'requestCancel' | 'cancel' | 'cancelKeep'
export type CancelPrompt = { groups: number; savings: number; wasPaused: boolean }
export type Disk = 'auto' | 'ssd' | 'hdd'
export type Stage = 'enumerate' | 'size' | 'partial' | 'full' | 'fingerprint' | 'compare' | 'done'
export type SortKey = 'savings' | 'size' | 'count' | 'type' | 'score'
export type Strategy = 'newest' | 'oldest' | 'shortest' | 'longest' | 'resolution'
export type Options = {
  roots: string[]
  mode: Mode
  kinds: Kind[]
  threshold: number
  minBytes: number
  maxBytes: number
  includes: string[]
  excludes: string[]
  excludedDirs: string[]
  disk: Disk
  workers: number
}
export const defaults: Options = {
  roots: [],
  mode: 'exact',
  kinds: ['image', 'text', 'video'],
  threshold: 85,
  minBytes: 0,
  maxBytes: 0,
  includes: [],
  excludes: [],
  excludedDirs: ['Windows', 'System Volume Information', '$RECYCLE.BIN', 'node_modules', '.git'],
  disk: 'auto',
  workers: 0,
}
export type FileItem = {
  id: number
  path: string
  size: number
  modified: number
  kind: Kind
  width: number
  height: number
  similarity: number
}
export type Group = { id: number; kind: Kind; score: number; savings: number; files: FileItem[] }
export type Progress = {
  stage: Stage
  scanned: number
  eligible: number
  done: number
  total: number
  errors: number
  skipped: number
  groups: number
  savings: number
  readBytes: number
  cacheHits: number
  elapsedMs: number
  rate: number
  paused: boolean
}
export type Report = {
  mode: Mode
  partial: boolean
  disk: Disk
  workers: number
  progress: Progress
  stages: {
    stage: Stage
    input: number
    output: number
    elapsedMs: number
    hits: number
    readBytes: number
  }[]
  warnings: string[]
  issues: string[]
  groups: Group[]
}
export type Preview = {
  image: string | null
  text: string | null
  format: string
  truncated: boolean
  width: number
  height: number
}
export type Entry = {
  id: number
  path: string
  time: number
  size: number
  success: boolean
  message: string
}
export type Cleanup = { entries: Entry[]; warning: string | null }
export type ScanState = {
  active: { session: string; options: Options; progress: Progress } | null
  results: { session: string; options: Options; report: Report } | null
}
export type ScanFinished = { session: string; error: string | null }
export type LoadedArchive =
  | { kind: 'result'; session: string; options: Options; report: Report }
  | { kind: 'progress'; session: string; options: Options; progress: Progress }
export function archiveName(prefix: string, ext: 'dsres' | 'dsprog') {
  const d = new Date()
  const pad = (v: number) => String(v).padStart(2, '0')
  return (
    prefix +
    '_' +
    d.getFullYear() +
    pad(d.getMonth() + 1) +
    pad(d.getDate()) +
    '_' +
    pad(d.getHours()) +
    pad(d.getMinutes()) +
    '.' +
    ext
  )
}
export const kindNames = { image: '图片', text: '文本', video: '视频', other: '其他' }
export const stageNames: Record<Stage, string> = {
  enumerate: '枚举文件',
  size: '大小分组',
  partial: '局部指纹',
  full: '全量哈希',
  fingerprint: '内容指纹',
  compare: '相似度计算',
  done: '已完成',
}
export const strategyNames: Record<Strategy, string> = {
  newest: '保留最新修改',
  oldest: '保留最旧修改',
  shortest: '保留最短路径',
  longest: '保留最长路径',
  resolution: '保留最高分辨率',
}
export const number = (n: number) => n.toLocaleString('zh-CN')
export function bytes(value: number) {
  const unit = Math.max(0, Math.min(5, Math.floor(Math.log2(value || 1) / 10)))
  return (
    String(Number((value / 1024 ** unit).toFixed(unit ? 2 : 0))) +
    ' ' +
    ['B', 'KB', 'MB', 'GB', 'TB', 'PB'][unit]
  )
}
export const score = (value: number) => String(Math.round(value * 100) / 100) + '%'
export const base = (path: string) =>
  path.slice(Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/')) + 1) || path
export const date = (ms: number) => {
  const d = new Date(ms)
  const pad = (v: number) => String(v).padStart(2, '0')
  return (
    d.getFullYear() +
    '-' +
    pad(d.getMonth() + 1) +
    '-' +
    pad(d.getDate()) +
    ' ' +
    pad(d.getHours()) +
    ':' +
    pad(d.getMinutes()) +
    ':' +
    pad(d.getSeconds())
  )
}
export function duration(ms: number) {
  if (ms < 1000) return String(Math.round(ms)) + ' 毫秒'
  if (ms < 60000) return (ms / 1000).toFixed(1) + ' 秒'
  return String(Math.floor(ms / 60000)) + ' 分 ' + Math.floor((ms / 1000) % 60) + ' 秒'
}
export function filtered(
  groups: Group[],
  search: string,
  kind: Kind | 'all',
  sort: SortKey,
  descending: boolean,
) {
  const q = search.trim().toLowerCase()
  const list = groups.filter(
    (g) =>
      (kind === 'all' || g.kind === kind) && (!q || g.files.some((f) => f.path.toLowerCase().includes(q))),
  )
  const compare = (a: Group, b: Group) => {
    switch (sort) {
      case 'count':
        return a.files.length - b.files.length
      case 'size':
        return a.files[0].size - b.files[0].size
      case 'type':
        return a.kind.localeCompare(b.kind)
      default:
        return a[sort] - b[sort]
    }
  }
  return list.sort((a, b) => (descending ? -1 : 1) * compare(a, b) || a.id - b.id)
}
export function choose(groups: Group[], strategy: Strategy) {
  const selected = new Set<number>()
  const value = (f: FileItem) => {
    switch (strategy) {
      case 'newest':
        return f.modified
      case 'oldest':
        return -f.modified
      case 'shortest':
        return -f.path.length
      case 'longest':
        return f.path.length
      case 'resolution':
        return f.width * f.height
    }
  }
  for (const g of groups) {
    if (strategy === 'resolution' && !g.files.every((f) => f.kind === 'image' && f.width * f.height > 0))
      continue
    const keep = g.files.reduce((best, f) => (value(f) > value(best) ? f : best))
    for (const f of g.files) if (f.id !== keep.id) selected.add(f.id)
  }
  return selected
}
export function afterRemoval(report: Report, entries: Entry[]): Report {
  const removed = new Set(entries.filter((e) => e.success).map((e) => e.id))
  const groups: Group[] = []
  for (const g of report.groups) {
    const files = g.files.filter((f) => !removed.has(f.id))
    if (files.length < 2 || (report.mode === 'similar' && removed.has(g.files[0].id))) continue
    if (files.length === g.files.length) {
      groups.push(g)
      continue
    }
    const savings = files.reduce((n, f) => n + f.size, 0) - files.reduce((n, f) => Math.max(n, f.size), 0)
    groups.push({
      ...g,
      files,
      kind: files[0].kind,
      savings,
      score: files.reduce((lowest, f) => Math.min(lowest, f.similarity), 100),
    })
  }
  return { ...report, groups }
}

export type ExtPreset = { label: string; exts: readonly string[] }

const imageExts = ['jpg', 'jpeg', 'png', 'webp', 'gif', 'bmp']
const videoExts = ['mp4', 'mkv', 'avi', 'mov', 'wmv', 'flv', 'webm', 'm4v', 'mpg', 'mpeg', 'mts', 'm2ts']

// Exact scans can hash any format. Similar scans are limited to the decoders
// registered by Kind::classify, and further restricted by the selected kinds.
const similarTypes: readonly (ExtPreset & { kind: Kind })[] = [
  { kind: 'image', label: '图片', exts: imageExts },
  {
    kind: 'text',
    label: '文本',
    exts: [
      'txt',
      'md',
      'json',
      'log',
      'csv',
      'xml',
      'java',
      'kt',
      'py',
      'rs',
      'toml',
      'ini',
      'yaml',
      'yml',
      'ts',
      'tsx',
      'js',
      'jsx',
      'html',
      'css',
      'sql',
      'c',
      'cpp',
      'h',
      'go',
      'srt',
      'tsv',
      'vue',
      'jsonl',
    ],
  },
  { kind: 'video', label: '视频', exts: videoExts },
]

export const includeExtPresets: readonly ExtPreset[] = [
  {
    label: '图片',
    exts: [...imageExts, 'heic', 'tif', 'tiff', 'raw', 'cr2', 'nef', 'arw', 'dng', 'psd'],
  },
  { label: '视频', exts: videoExts },
  { label: '音频', exts: ['mp3', 'flac', 'wav', 'aac', 'm4a', 'ogg', 'wma', 'ape'] },
  {
    label: '文档',
    exts: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'txt', 'md', 'csv', 'rtf', 'epub'],
  },
  { label: '压缩包', exts: ['zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz', 'tgz'] },
  { label: '安装包', exts: ['exe', 'msi', 'msix', 'appx', 'dmg', 'apk', 'deb'] },
  { label: '镜像文件', exts: ['iso', 'img', 'vhd', 'vhdx', 'vmdk', 'wim', 'esd'] },
]

export const excludeExtPresets: readonly ExtPreset[] = [
  {
    label: '临时与备份',
    exts: ['tmp', 'temp', 'bak', 'old', 'swp', 'swo', 'part', 'crdownload', 'download'],
  },
  { label: '日志与缓存', exts: ['log', 'cache', 'dmp', 'chk', 'db', 'db-wal', 'db-shm', 'db-journal'] },
  { label: '系统与快捷方式', exts: ['lnk', 'url', 'ini', 'sys', 'drv', 'cur', 'ani', 'icns'] },
  { label: '程序与运行库', exts: ['dll', 'exe', 'msi', 'ocx', 'cpl', 'pdb', 'lib', 'exp', 'so', 'dylib'] },
  { label: '编译产物', exts: ['obj', 'o', 'class', 'pyc', 'pyo', 'map', 'tsbuildinfo', 'lock'] },
  { label: '配置文件', exts: ['json', 'xml', 'yaml', 'yml', 'toml', 'cfg', 'conf', 'plist'] },
  { label: '压缩包', exts: ['zip', 'rar', '7z', 'tar', 'gz'] },
  { label: '镜像文件', exts: ['iso', 'img', 'vhd', 'vhdx', 'vmdk'] },
]

export function extensionPresets(options: Pick<Options, 'mode' | 'kinds'>) {
  if (options.mode === 'exact') return { include: includeExtPresets, exclude: excludeExtPresets }
  const include = similarTypes.filter((p) => options.kinds.includes(p.kind))
  const supported = new Set(include.flatMap((p) => p.exts))
  const exclude = excludeExtPresets
    .map((p) => ({ label: p.label, exts: p.exts.filter((ext) => supported.has(ext)) }))
    .filter((p) => p.exts.length)
  return { include, exclude }
}

export function hasScannableTypes(options: Pick<Options, 'mode' | 'kinds' | 'includes' | 'excludes'>) {
  const { mode, kinds, includes, excludes } = options
  const blocked = new Set(excludes.map(normalizeExt))
  const allowed = new Set(includes.map(normalizeExt))
  if (mode === 'exact') return !allowed.size || [...allowed].some((ext) => !blocked.has(ext))
  return similarTypes.some(
    (p) =>
      kinds.includes(p.kind) &&
      p.exts.some((ext) => (!allowed.size || allowed.has(ext)) && !blocked.has(ext)),
  )
}

export function normalizeExt(raw: string) {
  return raw.trim().replace(/^\*\./, '').replace(/^\.+/, '').toLowerCase()
}

export function parseExts(input: string) {
  const seen = new Set<string>()
  const result: string[] = []
  for (const part of input.split(/[,，;；\s]+/)) {
    const ext = normalizeExt(part)
    if (!ext || seen.has(ext)) continue
    seen.add(ext)
    result.push(ext)
  }
  return result
}

export function presetSelected(current: readonly string[], preset: readonly string[]) {
  if (!preset.length) return false
  const set = new Set(current)
  return preset.every((ext) => set.has(ext))
}

export function toggleExtPreset(
  input: string,
  target: readonly string[],
  allPresets: readonly { exts: readonly string[] }[],
) {
  const current = parseExts(input)
  if (presetSelected(current, target)) {
    const keepFromOtherPresets = new Set<string>()
    for (const p of allPresets) {
      if (p.exts === target) continue
      if (presetSelected(current, p.exts)) {
        for (const ext of p.exts) keepFromOtherPresets.add(ext)
      }
    }
    const remove = new Set(target.filter((ext) => !keepFromOtherPresets.has(ext)))
    return current.filter((ext) => !remove.has(ext)).join(', ')
  }
  const seen = new Set(current)
  const next = [...current]
  for (const ext of target) {
    if (!seen.has(ext)) {
      seen.add(ext)
      next.push(ext)
    }
  }
  return next.join(', ')
}
