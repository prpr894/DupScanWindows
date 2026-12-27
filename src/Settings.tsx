import { useState } from 'react'
import {
  FolderPlus,
  Plus,
  X,
  Folder,
  Fingerprint,
  Images,
  ChevronRight,
  SlidersHorizontal,
  ScanLine,
  Keyboard,
  TriangleAlert,
  Image,
  FileText,
  Film,
  ArrowRight,
  Check,
  LoaderCircle,
} from 'lucide-react'
import {
  base,
  defaults,
  extensionPresets,
  hasScannableTypes,
  parseExts,
  presetSelected,
  toggleExtPreset,
  type Disk,
  type Kind,
  type Options,
} from './model'
import { Modal } from './Common'

const split = (s: string) => [
  ...new Set(
    s
      .split(/[,，;；\n]/)
      .map((p) => p.trim())
      .filter(Boolean),
  ),
]
function Filters({
  options,
  save,
  close,
}: {
  options: Options
  save: (o: Options) => void
  close: () => void
}) {
  const [o, set] = useState(options)
  const [min, setMin] = useState(String(o.minBytes / 1024 || ''))
  const [max, setMax] = useState(String(o.maxBytes / 1048576 || ''))
  const [includes, setIncludes] = useState(o.includes.join(', '))
  const [excludes, setExcludes] = useState(o.excludes.join(', '))
  const [dirs, setDirs] = useState(o.excludedDirs.join('\n'))
  const minBytes = Math.round(Number(min) * 1024)
  const maxBytes = Math.round(Number(max) * 1048576)
  const invalid =
    ![minBytes, maxBytes].every((n) => Number.isSafeInteger(n) && n >= 0) ||
    (maxBytes > 0 && maxBytes < minBytes)
  function reset() {
    set({ ...o, disk: 'auto', workers: 0 })
    setIncludes('')
    setExcludes('')
    setDirs(defaults.excludedDirs.join('\n'))
    setMin('')
    setMax('')
  }
  const includeList = parseExts(includes)
  const excludeList = parseExts(excludes)
  const presets = extensionPresets(o)
  const validTypes = hasScannableTypes({ ...o, includes: includeList, excludes: excludeList })
  const excludeSet = new Set(excludeList)
  const overlap = includeList.filter((ext) => excludeSet.has(ext))
  return (
    <Modal
      title="过滤与性能"
      wide
      close={close}
      footer={
        <>
          <button className="link mr-auto" onClick={reset}>
            恢复默认
          </button>
          <button className="btn" onClick={close}>
            取消
          </button>
          <button
            className="btn primary"
            disabled={invalid}
            onClick={() =>
              save({
                ...o,
                minBytes,
                maxBytes,
                includes: includeList,
                excludes: excludeList,
                excludedDirs: split(dirs),
              })
            }
          >
            应用设置
          </button>
        </>
      }
    >
      <div className="form-grid">
        <label>
          最小文件大小（KB）
          <input
            type="number"
            min={0}
            placeholder="不限"
            value={min}
            onChange={(e) => setMin(e.target.value)}
          />
        </label>
        <label>
          最大文件大小（MB）
          <input
            type="number"
            min={0}
            placeholder="不限"
            value={max}
            onChange={(e) => setMax(e.target.value)}
          />
        </label>
        {invalid && <p className="col-span-2 amber">请输入有效的文件大小范围。</p>}
        <div className="field col-span-2">
          <div className="field-head">
            <label htmlFor="filter-includes">只扫描这些扩展名</label>
            {includes.trim() && (
              <button type="button" className="link field-clear" onClick={() => setIncludes('')}>
                清空
              </button>
            )}
          </div>
          <input
            id="filter-includes"
            placeholder={
              o.mode === 'similar'
                ? '留空扫描已选内容类型支持的扩展名'
                : '留空扫描全部类型，例如 jpg, png, txt'
            }
            value={includes}
            onChange={(e) => setIncludes(e.target.value)}
          />
          <div className="preset-row" role="group" aria-label="快速选择要扫描的扩展名类型">
            {presets.include.map((p) => {
              const active = presetSelected(includeList, p.exts)
              return (
                <button
                  key={p.label}
                  type="button"
                  aria-pressed={active}
                  title={'点击' + (active ? '移除' : '添加') + ' ' + p.exts.join(', ')}
                  className={'preset-chip' + (active ? ' active' : '')}
                  onClick={() => setIncludes(toggleExtPreset(includes, p.exts, presets.include))}
                >
                  {active && <Check />}
                  {p.label}
                </button>
              )
            })}
          </div>
          {o.mode === 'similar' && (
            <small>仅显示已选内容类型支持的预设。视频需 FFmpeg，.ts 按文本处理。</small>
          )}
        </div>
        <div className="field col-span-2">
          <div className="field-head">
            <label htmlFor="filter-excludes">忽略这些扩展名</label>
            {excludes.trim() && (
              <button type="button" className="link field-clear" onClick={() => setExcludes('')}>
                清空
              </button>
            )}
          </div>
          <input
            id="filter-excludes"
            placeholder="例如 tmp, bak, log"
            value={excludes}
            onChange={(e) => setExcludes(e.target.value)}
          />
          <div className="preset-row" role="group" aria-label="快速选择要忽略的扩展名类型">
            {presets.exclude.map((p) => {
              const active = presetSelected(excludeList, p.exts)
              return (
                <button
                  key={p.label}
                  type="button"
                  aria-pressed={active}
                  title={'点击' + (active ? '移除' : '添加') + ' ' + p.exts.join(', ')}
                  className={'preset-chip' + (active ? ' active' : '')}
                  onClick={() => setExcludes(toggleExtPreset(excludes, p.exts, presets.exclude))}
                >
                  {active && <Check />}
                  {p.label}
                </button>
              )
            })}
          </div>
          {overlap.length > 0 && <small className="amber">以下扩展名会被忽略。{overlap.join(', ')}</small>}
          {!validTypes && <p className="amber">没有符合条件的文件类型。请调整扩展名规则或扫描模式。</p>}
        </div>
        <label className="col-span-2">
          排除目录名称或完整路径
          <textarea rows={5} value={dirs} onChange={(e) => setDirs(e.target.value)} spellCheck={false} />
          <small>每行一个，可用逗号分隔。系统属性文件、链接与空文件始终跳过。</small>
        </label>
        <label>
          磁盘策略
          <select value={o.disk} onChange={(e) => set({ ...o, disk: e.target.value as Disk })}>
            <option value="auto">自动识别</option>
            <option value="ssd">SSD · 并发读取</option>
            <option value="hdd">HDD · 单线程顺序读取</option>
          </select>
        </label>
        <label>
          SSD 并发线程
          <select
            value={o.disk === 'hdd' ? 1 : o.workers}
            disabled={o.disk === 'hdd'}
            onChange={(e) => set({ ...o, workers: Number(e.target.value) })}
          >
            <option value={0}>自动（最多 8）</option>
            {[1, 2, 4, 6, 8, 12, 16, 24, 32].map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        </label>
      </div>
      <div className="hint mt-4">自动模式遇到机械硬盘或无法识别的设备时，使用单线程读取。</div>
    </Modal>
  )
}

export type ConfigProps = {
  options: Options
  change: (o: Options) => void
  busy: boolean
  ffmpeg: boolean | null
  browse: () => void
  add: (paths: string[]) => void
  scan: () => void
  running: boolean
}
const types = [
  ['image', '图片', Image],
  ['text', '文本', FileText],
  ['video', '视频', Film],
] as const
export function Settings({ options: o, change, busy, ffmpeg, browse, add, scan, running }: ConfigProps) {
  const [filters, setFilters] = useState(false)
  const [typing, setTyping] = useState(false)
  const [path, setPath] = useState('')
  function typed() {
    if (path.trim()) {
      add([path])
      setPath('')
      setTyping(false)
    }
  }
  function toggle(k: Kind) {
    const kinds = o.kinds.includes(k) ? o.kinds.filter((v) => v !== k) : [...o.kinds, k]
    change({ ...o, kinds })
  }
  const similar = o.mode === 'similar'
  const validTypes = hasScannableTypes(o)
  const configured =
    o.minBytes ||
    o.maxBytes ||
    o.includes.length ||
    o.excludes.length ||
    o.disk !== 'auto' ||
    o.workers ||
    o.excludedDirs.join(';') !== defaults.excludedDirs.join(';')
  return (
    <aside>
      <div className="settings">
        <fieldset disabled={busy} className="settings-body">
          <section className="locations">
            <div className="section-head">
              <h3>扫描位置{o.roots.length > 0 && <span className="count">{o.roots.length}</span>}</h3>
              <button
                className="icon ml-auto"
                title="手动输入路径"
                aria-label="手动输入路径"
                onClick={() => setTyping(!typing)}
              >
                <Keyboard />
              </button>
              {o.roots.length > 0 && (
                <button onClick={browse} className="link">
                  <Plus />
                  添加
                </button>
              )}
            </div>
            {typing && (
              <form
                className="path-input"
                onSubmit={(e) => {
                  e.preventDefault()
                  typed()
                }}
              >
                <input
                  autoFocus
                  placeholder="输入文件夹的完整路径"
                  value={path}
                  onChange={(e) => setPath(e.target.value)}
                  aria-label="文件夹路径"
                />
                <button className="icon" disabled={!path.trim()} aria-label="添加路径">
                  <ArrowRight />
                </button>
              </form>
            )}
            {!o.roots.length ? (
              <button className="picker" onClick={browse}>
                <FolderPlus />
                <strong>添加文件夹</strong>
                <span>支持多选或拖放文件夹</span>
              </button>
            ) : (
              <div className="roots">
                {o.roots.map((p, i) => (
                  <div className="root" key={p}>
                    <Folder />
                    <div className="min-w-0 grow" title={p}>
                      <strong className="block truncate">{base(p)}</strong>
                      <div className="truncate">{p}</div>
                    </div>
                    <button
                      aria-label={'移除 ' + base(p)}
                      className="icon"
                      onClick={() => change({ ...o, roots: o.roots.filter((_, j) => j !== i) })}
                    >
                      <X />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </section>
          <div className="settings-bottom">
            <section>
              <h3>扫描模式</h3>
              <div className="modes">
                {(['exact', 'similar'] as const).map((m) => (
                  <button
                    key={m}
                    aria-pressed={o.mode === m}
                    className={'mode ' + (o.mode === m ? 'active' : '')}
                    onClick={() => {
                      if (o.mode !== m) change({ ...o, mode: m })
                    }}
                  >
                    {m === 'exact' ? <Fingerprint /> : <Images />}
                    <div className="text-left grow">
                      <strong>{m === 'exact' ? '精确重复' : '相似内容'}</strong>
                      <span>{m === 'exact' ? '极速指纹，匹配相同文件' : '图片、文本与视频相似度'}</span>
                    </div>
                    <i>{o.mode === m && <Check />}</i>
                  </button>
                ))}
              </div>
              {similar && (
                <div className="similar-settings">
                  <div className="flex gap-2">
                    {types.map(([k, label, Icon]) => (
                      <button
                        key={k}
                        className={'chip ' + (o.kinds.includes(k) ? 'active' : '')}
                        aria-pressed={o.kinds.includes(k)}
                        onClick={() => toggle(k)}
                      >
                        <Icon />
                        {label}
                      </button>
                    ))}
                  </div>
                  <label className="range">
                    相似度阈值 <strong>{o.threshold}%</strong>
                    <input
                      type="range"
                      min={50}
                      max={100}
                      value={o.threshold}
                      onChange={(e) => change({ ...o, threshold: Number(e.target.value) })}
                      style={{
                        background:
                          'linear-gradient(to right, var(--blue) ' +
                          (o.threshold - 50) * 2 +
                          '%, #dfe5f0 0%)',
                      }}
                    />
                  </label>
                  {ffmpeg === false && o.kinds.includes('video') && (
                    <p className="notice warning">
                      <TriangleAlert />
                      未检测到 FFmpeg，将跳过视频。
                    </p>
                  )}
                  {!o.kinds.length && <p className="notice warning">请至少选择一种内容。</p>}
                </div>
              )}
            </section>
            {!validTypes && (!similar || o.kinds.length > 0) && (
              <p className="notice warning">
                <TriangleAlert />
                没有符合条件的文件类型，请调整扩展名规则。
              </p>
            )}
            <button className="filter-button" onClick={() => setFilters(true)}>
              <SlidersHorizontal />
              过滤与性能 <span className="ml-auto">{configured ? '已自定义' : '默认'}</span>
              <ChevronRight />
            </button>
          </div>
        </fieldset>
      </div>
      <div className="launch">
        <button className="btn primary" disabled={busy || !o.roots.length || !validTypes} onClick={scan}>
          {running ? <LoaderCircle className="animate-spin" /> : <ScanLine />}
          {running ? '扫描中…' : '开始扫描'}
        </button>
      </div>
      {filters && (
        <Filters
          options={o}
          save={(v) => {
            change(v)
            setFilters(false)
          }}
          close={() => setFilters(false)}
        />
      )}
    </aside>
  )
}
