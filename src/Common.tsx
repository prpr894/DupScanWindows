import { useEffect, useRef, type ReactNode } from 'react'
import { useVirtualizer } from '@tanstack/react-virtual'
import {
  X,
  FileText,
  FileImage,
  FileVideo,
  File,
  AlertTriangle,
  CheckCircle2,
  ShieldCheck,
  FolderSearch,
  Gauge,
  Recycle,
  Info,
} from 'lucide-react'
import type { CancelPrompt, Kind, Report, Entry } from './model'
import { bytes, date, duration, number, stageNames } from './model'

export function Modal({
  title,
  children,
  close,
  footer,
  wide = false,
  busy = false,
}: {
  title: string
  children: ReactNode
  close: () => void
  footer?: ReactNode
  wide?: boolean
  busy?: boolean
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const el = ref.current!
    el.showModal()
    return () => el.close()
  }, [])
  return (
    <dialog
      ref={ref}
      className={'modal' + (wide ? ' wide' : '')}
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault()
        if (!busy) close()
      }}
      onClick={(e) => {
        if (e.target === ref.current && !busy) close()
      }}
    >
      <div className="modal-card">
        <header>
          <h2>{title}</h2>
          <button disabled={busy} className="icon" aria-label="关闭" onClick={close}>
            <X />
          </button>
        </header>
        <div className="modal-body">{children}</div>
        {footer && <footer>{footer}</footer>}
      </div>
    </dialog>
  )
}

export function Rows({
  count,
  size,
  render,
  className = '',
}: {
  count: number
  size: number
  render: (index: number) => ReactNode
  className?: string
}) {
  const parent = useRef<HTMLDivElement>(null)
  const virtual = useVirtualizer({
    count,
    estimateSize: () => size,
    getScrollElement: () => parent.current,
    overscan: 6,
  })
  return (
    <div className={'rows ' + className} ref={parent}>
      <div style={{ height: virtual.getTotalSize(), position: 'relative' }}>
        {virtual.getVirtualItems().map((v) => (
          <div
            key={v.key}
            className="absolute top-0 inset-x-0"
            style={{ height: v.size, transform: 'translateY(' + v.start + 'px)' }}
          >
            {render(v.index)}
          </div>
        ))}
      </div>
    </div>
  )
}

const files = { image: FileImage, text: FileText, video: FileVideo, other: File }
export function FileIcon({ kind }: { kind: Kind }) {
  const Icon = files[kind]
  return (
    <span className={'file-icon ' + kind}>
      <Icon />
    </span>
  )
}

export function CancelModal({
  prompt,
  busy,
  close,
  act,
}: {
  prompt: CancelPrompt
  busy: boolean
  close: () => void
  act: (action: 'cancel' | 'cancelKeep' | 'resume') => void
}) {
  return (
    <Modal
      title="取消扫描后保留结果？"
      busy={busy}
      close={close}
      footer={
        <>
          <button className="btn discard mr-auto" disabled={busy} onClick={() => act('cancel')}>
            放弃结果
          </button>
          <button className="btn" disabled={busy} onClick={() => act('resume')}>
            继续扫描
          </button>
          <button className="btn primary" disabled={busy} onClick={() => act('cancelKeep')}>
            保留结果
          </button>
        </>
      }
    >
      <p className="cancel-count">
        扫描已暂停。已确认 <b>{number(prompt.groups)} 组</b>，预计可释放 <b>{bytes(prompt.savings)}</b>。
      </p>
      <p className="hint mt-3">
        保留后可以预览、勾选和清理这些文件，也可点击“保存结果”以便下次查看。放弃只会清空列表，不会删除文件。
      </p>
    </Modal>
  )
}

export function ReportModal({ report: r, close }: { report: Report; close: () => void }) {
  return (
    <Modal wide title="扫描报告" close={close}>
      <div className="report-info">
        <Gauge /> {r.disk.toUpperCase()} · {r.workers} 个读取线程{' '}
        <span>用时 {duration(r.progress.elapsedMs)}</span>
        <span>{number(r.progress.rate)} 文件/秒</span>
        <span>命中缓存 {number(r.progress.cacheHits)} 次</span>
      </div>
      {r.partial && (
        <div className="notice warning">
          <AlertTriangle />
          扫描在“{stageNames[r.progress.stage]}”阶段取消，已处理 {number(r.progress.done)} /{' '}
          {number(r.progress.total)} 个候选文件。仅保留已确认的 {number(r.progress.groups)}{' '}
          组，列表可能不完整。
        </div>
      )}
      {r.warnings.map((w, i) => (
        <div key={i} className="notice warning">
          <AlertTriangle />
          {w}
        </div>
      ))}
      <table>
        <thead>
          <tr>
            <th>扫描阶段</th>
            <th>输入文件</th>
            <th>保留文件</th>
            <th>缓存命中</th>
            <th>耗时</th>
          </tr>
        </thead>
        <tbody>
          {r.stages.map((s) => (
            <tr key={s.stage}>
              <td>{stageNames[s.stage]}</td>
              <td>{number(s.input)}</td>
              <td>{number(s.output)}</td>
              <td>{number(s.hits)}</td>
              <td>{s.elapsedMs.toFixed(1)} ms</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="notice muted">
        <Info />
        扫描时发现 {number(r.progress.groups)} 组，可释放约 {bytes(r.progress.savings)}
        。空间按每组保留最大文件估算，移入回收站后需清空回收站才能回收磁盘空间。
      </div>
      <h3>
        跳过 {number(r.progress.skipped)} 项 · 异常 {number(r.progress.errors)} 项
      </h3>
      <p className="hint">跳过项包含过滤掉的文件与目录、空文件、链接及受保护项。最多显示前 100 条异常。</p>
      <div className="issues">
        {r.issues.map((s, i) => (
          <div key={i}>{s}</div>
        ))}
      </div>
    </Modal>
  )
}

export function HistoryModal({
  entries,
  close,
  last,
}: {
  entries: Entry[]
  close: () => void
  last: boolean
}) {
  const successes = entries.filter((e) => e.success)
  return (
    <Modal wide title={last ? '清理结果' : '操作记录'} close={close}>
      {entries.length === 0 ? (
        <div className="blank">
          <Recycle />
          <h3>暂时没有清理记录</h3>
          <p>移入回收站的结果会记录在这里。</p>
        </div>
      ) : (
        <>
          <p className="report-info">
            {last ? '本次操作' : '最近的操作（最多 500 条）'}
            <span>成功 {number(successes.length)} 项</span>
            <span>失败 {number(entries.length - successes.length)} 项</span>
            <span>{bytes(successes.reduce((n, e) => n + e.size, 0))}</span>
          </p>
          <Rows
            count={entries.length}
            size={74}
            className="history"
            render={(i) => {
              const e = entries[i]
              return (
                <div className="log-row">
                  {e.success ? <CheckCircle2 className="green" /> : <AlertTriangle className="amber" />}
                  <div className="min-w-0 grow">
                    <div className="flex gap-3">
                      <strong className="truncate" title={e.message}>
                        {e.message}
                      </strong>
                      <span className="ml-auto shrink-0">{date(e.time)}</span>
                    </div>
                    <div className="truncate" title={e.path}>
                      {e.path}
                    </div>
                  </div>
                </div>
              )
            }}
          />
          <p className="hint">可以从 Windows 回收站还原已移入的文件。完整明细保存在本地 operations.jsonl。</p>
        </>
      )}
    </Modal>
  )
}
export function Help({ close }: { close: () => void }) {
  return (
    <Modal title="使用帮助" close={close}>
      <div className="guide">
        <FolderSearch />
        <section>
          <h3>选择扫描范围</h3>
          <p>添加一个或多个文件夹，也可以选择驱动器根目录。默认跳过常见系统目录、空文件、链接和离线文件。</p>
          <p>
            取消扫描时，如果已有匹配组，可以保留结果、放弃结果或继续扫描。重新扫描、更改扫描条件或关闭应用前，可点击“保存结果”将完整或部分结果存为
            .dsres 文件。
          </p>
          <p>
            要稍后继续扫描，请先暂停，再点击“保存进度”生成 .dsprog
            文件。用“加载存档”打开结果或恢复进度。恢复后的扫描保持暂停，加载结果后需重新勾选。
          </p>
        </section>
        <Gauge />
        <section>
          <h3>精确重复与相似内容</h3>
          <p>
            精确模式先比大小和三段指纹，再用完整 BLAKE3
            确认。相似模式按每组首个文件比对，显示组内最低匹配分。图像和视频的感知哈希即使为
            100%，文件也可能不同。
          </p>
          <p>
            文本支持 UTF-8、带 BOM 的 UTF-16 和 GB18030/GBK，单文件上限 256 MiB。
            超过 32,768 字符时按连续四字片段估算相似度。快速筛选可能漏掉改动分散的文本，清理前请核对原文。
            视频需要 PATH 中可用的 FFmpeg。
          </p>
        </section>
        <ShieldCheck />
        <section>
          <h3>勾选与清理</h3>
          <p>
            勾选表示准备移入回收站。智能勾选会替换当前选择，仅覆盖筛选出的组。每组至少保留一份。分辨率策略只处理已知尺寸的图片组。
          </p>
          <p>请先对比相似内容，再确认清理。若移除了相似组的首个文件，请重新扫描以更新匹配关系。</p>
        </section>
      </div>
      <div className="notice muted">
        <Info />
        所有分析都在本机完成。索引和存档含文件路径与指纹，请妥善保管。操作记录保存在本机应用数据目录。
      </div>
    </Modal>
  )
}
