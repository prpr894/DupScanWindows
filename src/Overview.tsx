import { useRef } from 'react'
import {
  Check,
  CheckCircle2,
  CirclePause,
  CirclePlay,
  ClipboardList,
  Clock3,
  Files,
  FolderOpen,
  HardDrive,
  Save,
  ScanSearch,
  ShieldCheck,
  Square,
  TriangleAlert,
  Zap,
} from 'lucide-react'
import {
  bytes,
  duration,
  number,
  stageNames,
  type Mode,
  type Progress,
  type Report,
  type Stage,
} from './model'

export function Overview({
  report,
  progress: p,
  running,
  showReport,
  cancelled,
  mode,
}: {
  report: Report | null
  progress: Progress | null
  running: boolean
  showReport: () => void
  cancelled: boolean
  mode: Mode
}) {
  const status = running
    ? p?.paused
      ? '已暂停'
      : '扫描中'
    : report
      ? report.partial
        ? '已取消 · 部分结果'
        : '已完成'
      : cancelled
        ? '已取消'
        : '待扫描'
  const savings = report ? report.groups.reduce((a, g) => a + g.savings, 0) : (p?.savings ?? 0)
  const [size, unit] = bytes(savings).split(' ')
  const alerts = report && (report.progress.errors > 0 || report.warnings.length > 0)
  const inStage = running && p && p.stage !== 'enumerate' && p.total > 0
  const firstLabel = inStage
    ? stageNames[p.stage] + ' · 共 ' + number(p.scanned) + ' 个文件'
    : running && p?.stage === 'enumerate'
      ? '正在枚举文件'
      : '已扫描文件'
  return (
    <>
      <header className="overview-heading">
        <h1>{report ? '扫描结果' : '扫描概览'}</h1>
        <span
          className={
            'state ' +
            (running ? (p?.paused ? 'paused' : 'live') : report?.partial ? 'paused' : report ? 'done' : '')
          }
        >
          <i />
          {status}
        </span>
        <div className="ml-auto flex items-center gap-4">
          {p && (
            <span className="stat-mini">
              <Clock3 />
              {duration(p.elapsedMs)}
            </span>
          )}
          {report && (
            <button onClick={showReport} className={'link ' + (alerts ? 'amber' : '')}>
              {alerts ? <TriangleAlert /> : <ClipboardList />}扫描报告
              {alerts ? ' · ' + (report.progress.errors + report.warnings.length) + ' 条提示' : ''}
            </button>
          )}
        </div>
      </header>
      <section className="metrics">
        <div>
          <span className="metric-icon blue">
            <ScanSearch />
          </span>
          <div>
            <small>{firstLabel}</small>
            {inStage ? (
              <strong>
                {number(p.done)}
                <em>/ {number(p.total)}</em>
              </strong>
            ) : (
              <strong>
                {number(p?.scanned || 0)}
                <em>个</em>
              </strong>
            )}
          </div>
        </div>
        <div>
          <span className="metric-icon purple">
            <Files />
          </span>
          <div>
            <small>{mode === 'similar' ? '相似文件组' : '重复文件组'}</small>
            <strong>
              {number(report?.groups.length ?? p?.groups ?? 0)}
              <em>组</em>
            </strong>
          </div>
        </div>
        <div>
          <span className="metric-icon teal">
            <HardDrive />
          </span>
          <div>
            <small>预计可释放</small>
            <strong>
              {size}
              <em>{unit}</em>
            </strong>
          </div>
        </div>
      </section>
    </>
  )
}

function Artwork() {
  return (
    <svg
      className="artwork"
      width="296"
      height="178"
      viewBox="0 0 296 178"
      fill="none"
      role="img"
      aria-label="文件扫描"
    >
      <defs>
        <linearGradient id="back" x1="70" y1="64" x2="203" y2="151" gradientUnits="userSpaceOnUse">
          <stop stopColor="#77a3ff" />
          <stop offset="1" stopColor="#315ad6" />
        </linearGradient>
        <linearGradient id="front" x1="144" y1="76" x2="122" y2="163" gradientUnits="userSpaceOnUse">
          <stop stopColor="#84b4ff" />
          <stop offset="1" stopColor="#4676eb" />
        </linearGradient>
        <linearGradient id="sheet" x1="130" y1="18" x2="130" y2="119" gradientUnits="userSpaceOnUse">
          <stop stopColor="#fff" />
          <stop offset="1" stopColor="#ebf1ff" />
        </linearGradient>
        <linearGradient id="glass" x1="170" y1="108" x2="217" y2="151" gradientUnits="userSpaceOnUse">
          <stop stopColor="#f6fbff" />
          <stop offset="1" stopColor="#c7ddff" />
        </linearGradient>
        <radialGradient id="glow">
          <stop stopColor="#dfeaff" />
          <stop offset="1" stopColor="#f4f8ff" stopOpacity="0" />
        </radialGradient>
      </defs>
      <ellipse cx="148" cy="92" rx="146" ry="85" fill="url(#glow)" />
      <ellipse cx="149" cy="157" rx="99" ry="9" fill="#e7efff" opacity=".82" />
      <circle cx="146" cy="88" r="82" stroke="#e3ecff" strokeDasharray="4 6" />
      <path
        d="M37 83h10m-5-5v10m180-53h12m-6-6v12M57 121h6m-3-3v6"
        stroke="#8cb6ff"
        strokeWidth="2.6"
        strokeLinecap="round"
      />
      <circle cx="73" cy="40" r="3" stroke="#97baff" strokeWidth="2" />
      <circle cx="255" cy="93" r="3" fill="#8bdfdb" />
      <circle cx="238" cy="131" r="2" fill="#aecafa" />
      <path
        d="M72 62c-.6-7 3-11 10-11h39c4 0 6 2 9 5l8 9h62q12 0 12 12l-6 65q-1 10-12 10H94q-10 0-11-10z"
        fill="url(#back)"
      />
      <g transform="rotate(-10 142 86)">
        <rect
          x="100"
          y="31"
          width="74"
          height="91"
          rx="8"
          fill="#c2d8ff"
          stroke="#9bbcff"
          strokeWidth="1.6"
        />
        <path d="M110 48h36m-36 10h48m-48 10h42" stroke="white" strokeWidth="4" strokeLinecap="round" />
      </g>
      <g transform="rotate(8 155 75)">
        <path
          d="M123 30q0-8 8-8h46l19 19v70q0 8-8 8h-57q-8 0-8-8z"
          fill="url(#sheet)"
          stroke="#93b7fe"
          strokeWidth="1.6"
        />
        <path d="M177 22v13q0 6 6 6h13" fill="#d8e7ff" stroke="#93b7fe" strokeWidth="1.6" />
        <path d="M136 46h24m-24 11h45m-45 11h38" stroke="#a4c2fc" strokeWidth="4.4" strokeLinecap="round" />
      </g>
      <path
        d="M86 90q-1-10 9-10h111q11 0 9 10l-10 53q-1 9-11 9H98q-11 0-11-10z"
        fill="url(#front)"
        stroke="#618ef7"
        strokeWidth="1.5"
      />
      <path d="M94 81h114" stroke="#b8d5ff" strokeWidth="2" strokeLinecap="round" />
      <path d="M107 100h15m-15 8h27" stroke="#e4edff" strokeWidth="4" strokeLinecap="round" />
      <path d="M201 134l22 21" stroke="#3458bd" strokeWidth="13" strokeLinecap="round" />
      <path d="M201 131l22 21" stroke="#6687ef" strokeWidth="9" strokeLinecap="round" />
      <circle cx="183" cy="117" r="29" fill="url(#glass)" stroke="#fff" strokeWidth="6" />
      <circle cx="183" cy="117" r="34" stroke="#90adf8" strokeWidth="1.6" />
      <path
        d="m171 118 8 8 16-18"
        stroke="#3066eb"
        strokeWidth="5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}

export function Empty({
  ready,
  report,
  browse,
  showReport,
  cancelled,
  loadArchive,
  saveResult,
  saving,
}: {
  ready: boolean
  report: Report | null
  browse: () => void
  showReport: () => void
  cancelled: boolean
  loadArchive: () => void
  saveResult: () => void
  saving: boolean
}) {
  if (report)
    return (
      <div className="canvas blank">
        <div className="complete-icon">
          <CheckCircle2 />
        </div>
        <h2>
          {report.progress.groups
            ? '已处理当前结果'
            : report.mode === 'exact'
              ? '未发现重复文件'
              : '未发现匹配的相似内容'}
        </h2>
        <p>
          {report.warnings[0] ??
            (report.progress.errors
              ? '部分文件未能读取，可在报告中查看原因。'
              : '可以调整扫描范围或设置，重新扫描。')}
        </p>
        <div className="flex gap-3">
          <button className="btn" onClick={showReport}>
            <ClipboardList />
            查看扫描报告
          </button>
          <button className="btn" disabled={saving} onClick={saveResult}>
            <Save />
            保存结果
          </button>
        </div>
      </div>
    )
  return (
    <section className="canvas empty">
      <div className="empty-body">
        <Artwork />
        <h2>{cancelled ? '扫描已取消' : ready ? '已准备好扫描' : '从一个文件夹开始'}</h2>
        <p>
          {ready
            ? '检查左侧的范围和扫描模式，点击“开始扫描”。'
            : '选择文件夹或驱动器，查找重复文件和相似内容。'}
        </p>
        {!ready && (
          <div className="flex gap-3 justify-center">
            <button className="btn primary" onClick={browse}>
              <FolderOpen />
              选择文件夹
            </button>
            <button className="btn" disabled={saving} onClick={loadArchive}>
              <FolderOpen />
              加载存档
            </button>
          </div>
        )}
      </div>
      <div className="assurance">
        <ShieldCheck />
        扫描不会修改文件，清理前需再次确认
      </div>
    </section>
  )
}
export function Scanning({
  p,
  mode,
  act,
  saveProgress,
  saving,
  stopping,
  pending,
}: {
  p: Progress | null
  mode: Mode
  act: (action: 'pause' | 'requestCancel' | 'resume') => void
  saveProgress: () => void
  saving: boolean
  stopping: boolean
  pending: boolean
}) {
  const steps: Stage[] =
    mode === 'exact' ? ['enumerate', 'size', 'partial', 'full'] : ['enumerate', 'fingerprint', 'compare']
  const stage = p?.stage ?? 'enumerate'
  const portion = p?.total ? Math.min(100, (100 * p.done) / p.total) : 0
  const anchor = useRef<{ stage: Stage; elapsedMs: number; done: number; readBytes: number } | null>(null)
  if (!p) {
    anchor.current = null
  } else if (!anchor.current || anchor.current.stage !== p.stage || p.elapsedMs < anchor.current.elapsedMs) {
    anchor.current = { stage: p.stage, elapsedMs: p.elapsedMs, done: p.done, readBytes: p.readBytes }
  }
  const base = anchor.current
  const stageElapsedSec = p && base ? Math.max(0.05, (p.elapsedMs - base.elapsedMs) / 1000) : 0
  const stageDone = p && base ? Math.max(0, p.done - base.done) : 0
  const stageRead = p && base ? Math.max(0, p.readBytes - base.readBytes) : 0
  const readRate = stageElapsedSec > 0 ? stageRead / stageElapsedSec : 0
  const doneRate = stageElapsedSec > 0 ? Math.round(stageDone / stageElapsedSec) : 0
  let rateText = number(p?.rate || 0) + ' 文件/秒'
  if (p && stage !== 'enumerate') {
    if (stage === 'partial' || stage === 'full') {
      rateText =
        stageRead > 0
          ? bytes(readRate) + '/秒 · 已读取 ' + bytes(p.readBytes)
          : number(doneRate) + ' 文件/秒 · 缓存复用'
    } else {
      rateText = number(doneRate) + ' 文件/秒' + (stageRead > 0 ? ' · 已读取 ' + bytes(p.readBytes) : '')
    }
  }
  return (
    <section className="canvas scanning">
      <div className={'radar ' + (p?.paused ? 'stopped' : '')}>
        <ScanSearch />
      </div>
      <h2>{stopping ? '正在取消…' : p?.paused ? '扫描已暂停' : '正在' + stageNames[stage]}</h2>
      <div className="scan-line">
        <div className="flex items-center justify-between">
          <span>
            <Zap />
            {rateText}
          </span>
          {p?.total ? (
            <span>
              {number(p.done)} / {number(p.total)} · {portion.toFixed(0)}%
            </span>
          ) : (
            <span>正在统计文件数量</span>
          )}
        </div>
        <div className="track">
          <div
            className={!p?.total && !p?.paused ? 'unknown' : ''}
            style={{ width: (p?.total ? portion : 35) + '%' }}
          />
        </div>
        <div className="steps">
          {steps.map((s, i) => (
            <span key={s} className={i <= steps.indexOf(stage) ? 'current' : ''}>
              <i>{i < steps.indexOf(stage) ? <Check /> : i + 1}</i>
              {stageNames[s]}
            </span>
          ))}
        </div>
      </div>
      <div className="flex gap-3">
        <button
          disabled={stopping || pending || saving}
          className="btn"
          onClick={() => act(p?.paused ? 'resume' : 'pause')}
        >
          {p?.paused ? <CirclePlay /> : <CirclePause />}
          {p?.paused ? '继续扫描' : '暂停扫描'}
        </button>
        {p?.paused && !stopping && (
          <button disabled={pending || saving} className="btn" onClick={saveProgress}>
            <Save />
            保存进度
          </button>
        )}
        <button disabled={stopping || pending || saving} className="btn" onClick={() => act('requestCancel')}>
          <Square />
          取消扫描
        </button>
      </div>
      <div className="assurance">
        缓存命中 {number(p?.cacheHits || 0)} 次　·　跳过 {number(p?.skipped || 0)} 项　·　异常{' '}
        {number(p?.errors || 0)} 项
      </div>
    </section>
  )
}
