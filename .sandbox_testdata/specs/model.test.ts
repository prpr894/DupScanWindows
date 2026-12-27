import { describe, expect, it } from 'vitest'
import {
  afterRemoval,
  base,
  bytes,
  choose,
  defaults,
  excludeExtPresets,
  extensionPresets,
  filtered,
  hasScannableTypes,
  includeExtPresets,
  parseExts,
  presetSelected,
  score,
  toggleExtPreset,
  type Entry,
  type FileItem,
  type Group,
  type Report,
  type Strategy,
} from '../../src/model'

function file(id: number, path: string, modified: number, width: number, similarity = 100): FileItem {
  return { id, path, modified, width, height: 30, size: 200 + id, kind: 'image', similarity }
}
const some: Group = {
  id: 2,
  kind: 'image',
  score: 87,
  savings: 403,
  files: [
    file(1, 'D:\\abc\\a.png', 5, 120),
    file(2, 'D:\\备份\\newer.png', 7, 240, 87),
    file(3, 'D:\\z.png', 2, 210, 99),
  ],
}
const text: Group = {
  id: 4,
  kind: 'text',
  score: 100,
  savings: 204,
  files: [4, 5].map((i) => ({ ...file(i, 'D:\\a' + i + '.txt', 3, 0), kind: 'text' })),
}
describe('file selection', () => {
  it.each<[Strategy, number]>([
    ['newest', 2],
    ['oldest', 3],
    ['shortest', 3],
    ['longest', 2],
    ['resolution', 2],
  ])('keeps one file for %s', (policy, keeper) => {
    const selection = choose([some], policy)
    expect(selection.size).toBe(2)
    expect(selection.has(keeper)).toBe(false)
  })
  it('breaks ties deterministically and never selects text by resolution', () => {
    expect([...choose([text], 'newest')]).toEqual([5])
    expect(choose([text], 'resolution').size).toBe(0)
  })
  it('selects only groups containing a matching path', () => {
    expect(filtered([some, text], '备份', 'all', 'savings', true)).toEqual([some])
    expect(filtered([some, text], 'NeWER.PNG', 'image', 'size', false)).toEqual([some])
    expect(filtered([some, text], '', 'text', 'count', true)).toEqual([text])
  })
  it('sorts a copy by all supported keys', () => {
    const original = [some, text]
    for (const sort of ['score', 'size', 'count', 'savings', 'type'] as const) {
      const desc = filtered(original, '', 'all', sort, true)
      const asc = filtered(original, '', 'all', sort, false)
      expect(desc[1]).toEqual(asc[0])
    }
    expect(original).toEqual([some, text])
  })
  it('keeps failures visible, removes successes and updates the group minimum', () => {
    const report = { mode: 'similar', groups: [some, text] } as Report
    const entries = [
      { id: 2, success: true },
      { id: 4, success: false },
    ] as Entry[]
    const updated = afterRemoval(report, entries)
    expect(updated.groups).toHaveLength(2)
    expect(updated.groups[0].score).toBe(99)
    expect(updated.groups[0].savings).toBe(201)
    expect(updated.groups[1]).toEqual(text)
    expect(afterRemoval(report, [{ id: 1, success: true } as Entry]).groups).toEqual([text])
  })
  it('preserves the partial status and original scan counts after processing the last group', () => {
    const report = {
      mode: 'exact',
      partial: true,
      progress: { stage: 'full', done: 2, total: 4, groups: 1, savings: text.savings },
      groups: [text],
    } as Report
    const result = afterRemoval(report, [{ id: text.files[1].id, success: true } as Entry])
    expect(result.groups).toEqual([])
    expect(result.partial).toBe(true)
    expect(result.progress).toEqual({ stage: 'full', done: 2, total: 4, groups: 1, savings: text.savings })
    expect(report.groups).toEqual([text])
  })
  it('uses the new first member for exact group type and keeps the original statistics', () => {
    const mixed: Group = {
      ...some,
      files: [some.files[0], { ...some.files[1], kind: 'text' }, some.files[2]],
    }
    const report = { mode: 'exact', groups: [mixed], progress: { groups: 1 } } as Report
    const result = afterRemoval(report, [{ id: mixed.files[0].id, success: true } as Entry])
    expect(result.groups[0].kind).toBe('text')
    expect(result.progress).toBe(report.progress)
    expect(report.groups[0].kind).toBe('image')
  })
  it('selects 10,020 independent copies without touching a keeper', () => {
    const groups = Array.from({ length: 10020 }, (_, i) => ({
      ...text,
      id: i,
      files: text.files.map((f, j) => ({ ...f, id: 2 * i + j })),
    }))
    const ids = choose(groups, 'oldest')
    expect(ids.size).toBe(10020)
    expect([...ids].every((i) => i % 2 === 1)).toBe(true)
  })
})
it('formats file metadata for Windows paths and a fractional threshold', () => {
  expect(base('E:\\')).toBe('E:\\')
  expect(base('E:\\甲\\文件 #.jpg')).toBe('文件 #.jpg')
  expect(bytes(0)).toBe('0 B')
  expect(bytes(314572800)).toBe('300 MB')
  expect(score(96.875)).toBe('96.88%')
})
describe('extension presets', () => {
  it('uses the native video suffixes and reserves ts for text', () => {
    const { include } = extensionPresets({ mode: 'similar', kinds: ['video'] })
    expect(include.map((preset) => preset.label)).toEqual(['视频'])
    expect(include[0].exts).toContain('mts')
    expect(include[0].exts).toContain('m2ts')
    expect(include[0].exts).not.toContain('ts')
    expect(includeExtPresets.find((p) => p.label === '视频')!.exts).toEqual(include[0].exts)
    const text = extensionPresets({ mode: 'similar', kinds: ['text'] })
    expect(text.include[0].exts).toContain('ts')
    expect(text.include[0].exts).not.toContain('mts')
  })
  it('only offers supported image formats and excludes in similar mode', () => {
    const { include, exclude } = extensionPresets({ mode: 'similar', kinds: ['image'] })
    expect(include.map((p) => p.label)).toEqual(['图片'])
    expect([...include[0].exts].sort()).toEqual(['bmp', 'gif', 'jpeg', 'jpg', 'png', 'webp'])
    expect(exclude.every((p) => p.exts.every((ext) => include[0].exts.includes(ext)))).toBe(true)
    expect(extensionPresets(defaults).include.some((p) => p.label === '音频')).toBe(true)
  })
  it('detects incompatible and fully excluded rules when switching modes and kinds', () => {
    const audio = { ...defaults, includes: ['mp3'] }
    expect(hasScannableTypes(audio)).toBe(true)
    expect(hasScannableTypes({ ...audio, mode: 'similar' })).toBe(false)
    expect(hasScannableTypes({ ...defaults, mode: 'similar', kinds: [] })).toBe(false)
    expect(hasScannableTypes({ ...defaults, mode: 'similar', kinds: ['video'], includes: ['ts'] })).toBe(
      false,
    )
    expect(hasScannableTypes({ ...defaults, mode: 'similar', kinds: ['video'], includes: ['*.MTS'] })).toBe(
      true,
    )
    expect(hasScannableTypes({ ...defaults, includes: ['jpg'], excludes: ['jpg'] })).toBe(false)
  })
  it('parses, normalizes and deduplicates extension rules', () => {
    expect(parseExts('*.JPG, .png; zip\npng  TAR')).toEqual(['jpg', 'png', 'zip', 'tar'])
  })
  it('toggles presets without removing custom extensions', () => {
    const archive = includeExtPresets.find((p) => p.label === '压缩包')!
    const added = toggleExtPreset('myext, zip', archive.exts, includeExtPresets)
    expect(parseExts(added)).toEqual(['myext', ...archive.exts])
    expect(presetSelected(parseExts(added), archive.exts)).toBe(true)
    const removed = toggleExtPreset(added, archive.exts, includeExtPresets)
    expect(parseExts(removed)).toEqual(['myext'])
  })
  it('keeps shared extensions belonging to another active preset', () => {
    const installer = includeExtPresets.find((p) => p.label === '安装包')!
    const runtime = excludeExtPresets.find((p) => p.label === '程序与运行库')!
    const combined = toggleExtPreset(installer.exts.join(', '), runtime.exts, [installer, runtime])
    const afterRemoveInstaller = parseExts(toggleExtPreset(combined, installer.exts, [installer, runtime]))
    expect(presetSelected(afterRemoveInstaller, runtime.exts)).toBe(true)
    expect(afterRemoveInstaller).toContain('exe')
    expect(afterRemoveInstaller).toContain('msi')
    expect(afterRemoveInstaller).not.toContain('dmg')
  })
})
