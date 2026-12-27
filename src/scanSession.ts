import type { ScanFinished } from './model'

// A fresh start_scan returns the report directly. Only a reconnected window
// or a restored progress archive needs to consume a completion notification.
// Completion can race the initial scan_state/load_archive reply.
export class ScanSession {
  private current = ''
  private source: 'command' | 'attaching' | 'event' | 'idle' = 'idle'
  private early = new Map<string, ScanFinished>()

  get active() {
    return this.current
  }

  start(id: string) {
    this.current = id
    this.source = 'command'
  }

  beginAttach() {
    this.source = 'attaching'
    this.early.clear()
  }

  attach(id?: string) {
    this.current = id ?? ''
    this.source = id ? 'event' : 'idle'
    const message = this.early.get(this.current)
    this.early.clear()
    return message && this.receive(message)
  }

  receive(message: ScanFinished): ScanFinished | undefined {
    if (this.source === 'attaching') {
      this.early.set(message.session, message)
    } else if (this.source === 'event' && this.current === message.session) {
      this.source = 'idle'
      return message
    }
  }

  finish(id: string) {
    if (!id || id !== this.current) return false
    this.current = ''
    this.source = 'idle'
    return true
  }
}
