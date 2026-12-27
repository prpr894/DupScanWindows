import { memo, useDeferredValue, useEffect, useMemo, useRef, useState } from 'react'
import { diffChars } from 'diff'
import {
  ArrowDownWideNarrow,
  ArrowUpNarrowWide,
  Check,
  ChevronDown,
  FolderOpen,
  Search,
  WandSparkles,
  Trash2,
  ShieldCheck,
  LoaderCircle,
  AlertTriangle,
  CircleCheck,
  Columns2,
  ChevronRight,
  ChevronLeft,
} from 'lucide-react'
import { api } from './bridge'
import { Modal, Rows, FileIcon } from './Common'
import {
  afterRemoval,
  base,
  bytes,
  choose,
  date,
  filtered,
  kindNames,
  number,
  score,
  strategyNames,
  type Entry,
  type FileItem,
  type Group,
  type Kind,
  type Preview,
  type Report,
  type SortKey,
  type Strategy,
} from './model'

type Warn = (text: string) => void
type Props = {
  report: Report
  session: string
  setReport: (r: Report) => void
  busy: boolean
  setCleaning: (v: boolean) => void
  log: (entries: Entry[]) => void
  warn: Warn
}
type Load = { id?: number; error?: string; data?: Preview }
function usePreview(session: string, id: number) {
  const [state, set] = useState<Load>({})
  useEffect(() => {
    let alive = true
    set({})
    const timer = window.setTimeout(
      () =>
        api
          .preview(session, id)
          .then((data) => {
            if (alive) set({ id, data })
          })
          .catch((e) => {
            if (alive) set({ id, error: String(e) })
          }),
      60,
    )
    return () => {
      alive = false
      window.clearTimeout(timer)
    }
  }, [session, id])
  return state.id === id ? state : {}
}
const TextCompare = memo(function TextCompare({
  left,
  right,
  first,
}: {
  left: string
  right: string
  first: boolean
}) {
  const parts = useMemo(() => diffChars(left, right, { timeout: 70, maxEditLength: 1800 }), [left, right])
  return (
    <pre>
      {parts
        ? parts.map((part, i) =>
            (first ? part.added : part.removed) ? null : (
              <span key={i} className={part.added ? 'added' : part.removed ? 'removed' : ''}>
                {part.value}
              </span>
            ),
          )
        : first
          ? left
          : right}
    </pre>
  )
})

function PreviewCard({
  file,
  preview,
  other,
  first,
  session,
  warn,
  selected,
  toggle,
}: {
  file: FileItem
  preview: Load
  other: Load
  first: boolean
  session: string
  warn: Warn
  selected: boolean
  toggle: () => void
}) {
  const { data: p, error } = preview
  const [expanded, expand] = useState(false)
  const meta = p?.width ? p.width + ' × ' + p.height + ' · ' : ''
  const left = first ? p?.text : other.data?.text
  const right = first ? other.data?.text : p?.text
  const format = p?.format || kindNames[file.kind]
  return (
    <article className={'preview-card ' + (selected ? 'marked' : '')}>
      <div className="preview-name">
        <input type="checkbox" aria-label={'勾选 ' + base(file.path)} checked={selected} onChange={toggle} />
        <strong className="truncate" title={file.path}>
          {base(file.path)}
        </strong>
        <button
          className="icon ml-auto"
          aria-label="打开所在文件夹"
          title="在资源管理器中选中"
          onClick={() => api.reveal(session, file.id).catch((e) => warn(String(e)))}
        >
          <FolderOpen />
        </button>
      </div>
      <div className={'preview-area ' + file.kind}>
        {error ? (
          <div className="preview-error" title={error}>
            <AlertTriangle />
            {error}
          </div>
        ) : !p ? (
          <LoaderCircle className="animate-spin" />
        ) : p.image ? (
          <img src={p.image} alt={base(file.path)} />
        ) : p.text !== null ? (
          left != null && right != null ? (
            <TextCompare left={left} right={right} first={first} />
          ) : (
            <pre>{p.text}</pre>
          )
        ) : (
          <div className="file-badge">
            <FileIcon kind={file.kind} />
            {format}
          </div>
        )}
      </div>
      <div className="metadata">
        <div className="truncate">
          {meta}
          {format}
          {p?.truncated ? ' · 摘要' : ''} · <b>{bytes(file.size)}</b>
        </div>
        <div className="truncate">{date(file.modified)}</div>
        <button
          className={'path ' + (expanded ? 'expanded' : '')}
          title={file.path}
          aria-expanded={expanded}
          onClick={() => expand(!expanded)}
        >
          {expanded || file.path.length <= 52
            ? file.path
            : file.path.slice(0, 3) + '…' + file.path.slice(-47)}
        </button>
      </div>
    </article>
  )
}

function Comparison({
  group: g,
  session,
  warn,
  selected,
  toggle,
  similar,
}: {
  group: Group
  session: string
  warn: Warn
  selected: Set<number>
  toggle: (file: FileItem) => void
  similar: boolean
}) {
  const [index, setIndex] = useState(1)
  const section = useRef<HTMLElement>(null)
  const a = g.files[0],
    b = g.files[index]
  const left = usePreview(session, a.id),
    right = usePreview(session, b.id)
  function compare(next: number) {
    if (next > 0 && next < g.files.length) setIndex(next)
    section.current?.scrollTo({ top: 0 })
  }
  return (
    <section className="comparison" ref={section}>
      <div className="compare-header">
        <Columns2 />
        <h3>文件对比</h3>
        {g.files.length > 2 ? (
          <div className="compare-switch">
            <button
              className="icon"
              aria-label="上一份对比"
              disabled={index === 1}
              onClick={() => compare(index - 1)}
            >
              <ChevronLeft />
            </button>
            <span title="与第一个文件对比">
              {index + 1} / {number(g.files.length)}
            </span>
            <button
              className="icon"
              aria-label="下一份对比"
              disabled={index === g.files.length - 1}
              onClick={() => compare(index + 1)}
            >
              <ChevronRight />
            </button>
          </div>
        ) : (
          <span className="count">2 个文件</span>
        )}
        <span className={'ml-auto ' + (similar ? 'similar-score' : 'identical')}>
          {similar ? '相似度 ' + score(b.similarity) : '内容完全一致'}
        </span>
      </div>
      <div className="pair">
        <PreviewCard
          file={a}
          preview={left}
          other={right}
          first={true}
          session={session}
          warn={warn}
          selected={selected.has(a.id)}
          toggle={() => toggle(a)}
        />
        <PreviewCard
          file={b}
          preview={right}
          other={left}
          first={false}
          session={session}
          warn={warn}
          selected={selected.has(b.id)}
          toggle={() => toggle(b)}
        />
      </div>
      {g.files.length > 2 && (
        <>
          <div className="group-label">
            组内文件<span>点击文件与首项对比</span>
          </div>
          <Rows
            count={g.files.length}
            className="variants"
            size={42}
            render={(i) => {
              const f = g.files[i]
              const showing = i === 0 || i === index
              return (
                <div className={'variant ' + (showing ? 'showing' : '')}>
                  <input
                    type="checkbox"
                    aria-label={'选择第 ' + (i + 1) + ' 项'}
                    checked={selected.has(f.id)}
                    onChange={() => toggle(f)}
                  />
                  <button
                    className="min-w-0 grow flex items-center gap-2"
                    onClick={() => compare(i)}
                    title={f.path}
                  >
                    <span className="truncate">{base(f.path)}</span>
                    <span className="ml-auto shrink-0">
                      {similar && i !== 0 ? score(f.similarity) + ' · ' : ''}
                      {bytes(f.size)}
                    </span>
                    {showing ? <Check /> : <ChevronRight />}
                  </button>
                  <button
                    className="icon"
                    title="打开所在文件夹"
                    onClick={() => api.reveal(session, f.id).catch((e) => warn(String(e)))}
                  >
                    <FolderOpen />
                  </button>
                </div>
              )
            }}
          />
        </>
      )}
    </section>
  )
}

function Confirm({
  files,
  size,
  similar,
  close,
  confirm,
  busy,
  error,
  hidden,
}: {
  files: FileItem[]
  size: number
  similar: boolean
  close: () => void
  confirm: () => void
  busy: boolean
  error: string
  hidden: number
}) {
  return (
    <Modal
      title="确认移入回收站"
      busy={busy}
      close={close}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={close}>
            取消
          </button>
          <button className="btn destructive" disabled={busy} onClick={confirm}>
            {busy ? <LoaderCircle className="animate-spin" /> : <Trash2 />}
            {busy ? '正在核验并移入…' : '确认移入回收站'}
          </button>
        </>
      }
    >
      <p className="confirm-text">
        将移入 <b>{number(files.length)}</b> 个文件，共 <b>{bytes(size)}</b>。
      </p>
      {similar && (
        <p className="notice warning">
          <AlertTriangle />
          相似文件可能有不同内容，请核对每一份文件。
        </p>
      )}
      {hidden > 0 && (
        <p className="notice warning">
          <AlertTriangle />
          其中 {number(hidden)} 个文件在当前筛选范围外，也将移入回收站。
        </p>
      )}
      <Rows
        className="confirm-list"
        count={files.length}
        size={52}
        render={(i) => (
          <div className="confirm-row" title={files[i].path}>
            <div className="truncate">{base(files[i].path)}</div>
            <div className="truncate">
              {files[i].path.length > 59
                ? files[i].path.slice(0, 3) + '…' + files[i].path.slice(-55)
                : files[i].path}
            </div>
          </div>
        )}
      />
      <div className="notice muted">
        <ShieldCheck />
        每组至少保留一份。文件若已变化或无法移入 Windows 回收站，将跳过并记录。
      </div>
      {error && <p className="notice warning">{error}</p>}
    </Modal>
  )
}

export function Results({ report, session, setReport, busy, setCleaning, log, warn }: Props) {
  const [search, setSearch] = useState('')
  const q = useDeferredValue(search)
  const [kind, setKind] = useState<Kind | 'all'>('all')
  const [sort, setSort] = useState<SortKey>('savings')
  const [descending, setDescending] = useState(true)
  const [focus, setFocus] = useState<number | null>(null)
  const [strategy, setStrategy] = useState<Strategy>('newest')
  const [selected, set] = useState(new Set<number>())
  const [confirm, setConfirm] = useState(false)
  const [error, setError] = useState('')
  const groups = useMemo(
    () => filtered(report.groups, q, kind, sort, descending),
    [report.groups, q, kind, sort, descending],
  )
  const group = groups.find((g) => g.id === focus) ?? groups[0]
  const similar = report.mode === 'similar'
  const chosen = useMemo(() => {
    const files: FileItem[] = []
    let size = 0
    if (selected.size)
      for (const g of report.groups)
        for (const f of g.files)
          if (selected.has(f.id)) {
            files.push(f)
            size += f.size
          }
    return { files, size }
  }, [report.groups, selected])
  const hidden = useMemo(() => {
    if (!selected.size || groups.length === report.groups.length) return 0
    let n = selected.size
    for (const g of groups) for (const f of g.files) if (selected.has(f.id)) n--
    return n
  }, [selected, groups, report.groups.length])
  function toggle(file: FileItem) {
    const ids = new Set(selected)
    if (ids.has(file.id)) ids.delete(file.id)
    else if (group.files.every((f) => f.id === file.id || ids.has(f.id))) {
      warn('每组至少需要保留一个文件')
      return
    } else ids.add(file.id)
    set(ids)
  }
  function smart() {
    const next = choose(groups, strategy)
    if (!next.size) {
      warn('没有可用的图片分辨率信息')
      return
    }
    set(next)
    warn('已按“' + strategyNames[strategy] + '”勾选 ' + number(next.size) + ' 个文件，请核对后清理。')
  }
  async function execute() {
    if (busy || !chosen.files.length || chosen.files.length !== selected.size) return
    setCleaning(true)
    setError('')
    try {
      const result = await api.clean(
        session,
        chosen.files.map((file) => file.id),
      )
      setReport(afterRemoval(report, result.entries))
      set(new Set())
      setConfirm(false)
      log(result.entries)
      if (result.warning) warn(result.warning)
    } catch (e) {
      setError(String(e))
    } finally {
      setCleaning(false)
    }
  }
  return (
    <div className="result-layout">
      <div className="toolbar">
        <label className="search">
          <Search />
          <input
            type="search"
            value={search}
            onChange={(e) => {
              setFocus(null)
              setSearch(e.target.value)
            }}
            placeholder="搜索文件名或路径"
          />
        </label>
        <select
          aria-label="文件类型"
          value={kind}
          onChange={(e) => {
            setFocus(null)
            setKind(e.target.value as Kind | 'all')
          }}
        >
          <option value="all">所有类型</option>
          {Object.entries(kindNames).map(([v, k]) => (
            <option key={v} value={v}>
              {k}
            </option>
          ))}
        </select>
        <div className="sort">
          <select
            value={sort}
            aria-label="排序方式"
            onChange={(e) => {
              setFocus(null)
              setSort(e.target.value as SortKey)
            }}
          >
            <option value="savings">可释放空间</option>
            <option value="size">文件大小</option>
            <option value="count">文件数量</option>
            <option value="type">文件类型</option>
            <option value="score">相似度</option>
          </select>
          <button
            className="icon"
            aria-label="切换排序方向"
            title={descending ? '当前降序' : '当前升序'}
            onClick={() => {
              setFocus(null)
              setDescending(!descending)
            }}
          >
            {descending ? <ArrowDownWideNarrow /> : <ArrowUpNarrowWide />}
          </button>
        </div>
        <div className="smart ml-auto">
          <div className="relative">
            <select
              value={strategy}
              aria-label="保留策略"
              onChange={(e) => setStrategy(e.target.value as Strategy)}
            >
              {Object.entries(strategyNames).map(([v, s]) => (
                <option key={v} value={v}>
                  {s}
                </option>
              ))}
            </select>
            <ChevronDown />
          </div>
          <button
            className="btn light"
            disabled={busy || !groups.length || q !== search}
            onClick={smart}
            title="只对筛选结果应用，将替换已有勾选"
          >
            <WandSparkles />
            智能勾选
          </button>
        </div>
      </div>
      {!groups.length ? (
        <div className="blank grow">
          <Search />
          <h3>未找到匹配的组</h3>
          <button
            className="link"
            onClick={() => {
              setSearch('')
              setKind('all')
            }}
          >
            清除筛选
          </button>
        </div>
      ) : (
        <div className="result-body">
          <div className="list">
            <div className="list-label">
              {similar ? '相似组' : '重复组'}
              <span>{number(groups.length)}</span>
            </div>
            <Rows
              count={groups.length}
              className="group-rows"
              key={[q, kind, sort, descending, report.groups.length].join(':')}
              size={78}
              render={(i) => {
                const g = groups[i],
                  f = g.files[0]
                const count = g.files.reduce((n, v) => n + Number(selected.has(v.id)), 0)
                return (
                  <button
                    className={'group-row ' + (group.id === g.id ? 'active' : '')}
                    data-group={g.id}
                    onClick={() => setFocus(g.id)}
                  >
                    <FileIcon kind={g.kind} />
                    <div className="grow min-w-0">
                      <div className="flex gap-2">
                        <strong className="truncate" title={f.path}>
                          {base(f.path)}
                        </strong>
                        {count > 0 && <em className="ml-auto shrink-0">已选 {count}</em>}
                      </div>
                      <div className="group-summary">
                        {number(g.files.length)} 个 · {similar ? score(g.score) : bytes(f.size)}
                        <span className="ml-auto" title="预计可释放空间">
                          省 {bytes(g.savings)}
                        </span>
                      </div>
                    </div>
                  </button>
                )
              }}
            />
          </div>
          <Comparison
            key={group.id + '-' + group.files.length}
            group={group}
            session={session}
            selected={selected}
            toggle={toggle}
            warn={warn}
            similar={similar}
          />
        </div>
      )}
      <footer className="selection">
        <CircleCheck />
        <span>
          已选 <b>{number(selected.size)}</b> 个文件
        </span>
        <span>
          共 <b>{bytes(chosen.size)}</b>
        </span>
        {selected.size > 0 && (
          <button className="link" onClick={() => set(new Set())}>
            清空选择
          </button>
        )}
        <button
          className="btn destructive ml-auto"
          disabled={busy || !selected.size || chosen.files.length !== selected.size}
          onClick={() => {
            setError('')
            setConfirm(true)
          }}
        >
          <Trash2 />
          移入回收站
        </button>
      </footer>
      {confirm && (
        <Confirm
          files={chosen.files}
          hidden={hidden}
          size={chosen.size}
          similar={similar}
          busy={busy}
          error={error}
          close={() => setConfirm(false)}
          confirm={execute}
        />
      )}
    </div>
  )
}
