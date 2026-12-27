// Where a streamed download goes (feature 46 §4): straight to disk where the browser can, else through
// the service worker, else through memory.
import {APP_BASE} from '@/lib/constants'

export interface Sink {
    /** Resolves once everything is handed to the browser. Aborts `job` when the browser cancels. */
    save: (name: string, stream: ReadableStream<Uint8Array>, job: AbortController) => Promise<void>
    /** The most one file may hold. */
    maxBytes: number
}

interface SaveFilePicker {
    showSaveFilePicker?: (options: {
        suggestedName: string
        types: { description: string; accept: Record<string, string[]> }[]
    }) => Promise<{ createWritable: () => Promise<WritableStream<Uint8Array>> }>
}

const picker = () => (window as unknown as SaveFilePicker).showSaveFilePicker
const worker = () => navigator.serviceWorker?.controller ?? null

const IN_MEMORY_MAX = 1024 ** 3

/** What {@link chooseSink} will offer, for the dialog to announce the split. */
export const sinkMaxBytes = () => (picker() || worker() ? Infinity : IN_MEMORY_MAX)

/** Call it from the click itself: the file picker needs one. `null` when the user closes the picker. */
export async function chooseSink(name: string): Promise<Sink | null> {
    const pick = picker()
    if (pick) {
        try {
            const file = await pick.call(window, {
                suggestedName: name,
                types: [{description: 'Zip archive', accept: {'application/zip': ['.zip']}}],
            })
            return {
                maxBytes: Infinity,
                save: async (_, stream, job) => stream.pipeTo(await file.createWritable(), {signal: job.signal}),
            }
        } catch (e) {
            if (e instanceof DOMException && e.name === 'AbortError') return null
        }
    }
    const sw = worker()
    if (sw) return {maxBytes: Infinity, save: (n, stream, job) => saveThroughWorker(sw, n, stream, job)}
    return {maxBytes: IN_MEMORY_MAX, save: async (n, stream) => saveBlobAs(await new Response(stream).blob(), n)}
}

/** Hand `blob` to the browser as a download named `name`. */
export function saveBlobAs(blob: Blob, name: string): void {
    const objectUrl = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = objectUrl
    a.download = name
    document.body.appendChild(a)
    a.click()
    a.remove()
    // Firefox drops the download if the blob URL is revoked synchronously.
    setTimeout(() => URL.revokeObjectURL(objectUrl), 60_000)
}

/** Browsers stop a worker that receives no message for about 30 s, even while it streams. */
const PING_MS = 5_000
const START_TIMEOUT_MS = 20_000

/** `sw.js` answers `download/<key>` with what comes over the port, one chunk per `pull`. */
function saveThroughWorker(
    sw: ServiceWorker, name: string, stream: ReadableStream<Uint8Array>, job: AbortController,
): Promise<void> {
    const key = crypto.randomUUID()
    const {port1: port, port2} = new MessageChannel()
    const reader = stream.getReader()
    // An iframe, not a link: in Safari, a navigation cancels the page's own requests.
    const frame = document.createElement('iframe')
    frame.hidden = true
    const ping = setInterval(() => sw.postMessage({type: 'ping'}), PING_MS)

    return new Promise<void>((resolve, reject) => {
        const timeout = setTimeout(
            () => reject(new Error('The browser did not start the download. Reload the page and try again.')),
            START_TIMEOUT_MS,
        )
        port.onmessage = async ({data}: MessageEvent<'ready' | 'pull' | 'cancel'>) => {
            if (data === 'ready') {
                frame.src = new URL(`download/${key}`, APP_BASE).href
                document.body.append(frame)
                return
            }
            clearTimeout(timeout)
            if (data === 'cancel') {
                job.abort()
                return reject(job.signal.reason)
            }
            try {
                const {done, value} = await reader.read()
                if (done) {
                    port.postMessage({})
                    return resolve()
                }
                const chunk = value.slice()
                port.postMessage({chunk}, [chunk.buffer])
            } catch (e) {
                port.postMessage({error: String(e)})
                reject(e)
            }
        }
        sw.postMessage({
            type: 'download',
            key,
            headers: {
                'Content-Type': 'application/zip',
                'Content-Disposition': `attachment; filename*=UTF-8''${encodeRfc5987(name)}`,
            },
        }, [port2])
    }).finally(() => {
        clearInterval(ping)
        void reader.cancel().catch(() => {})
        // Later, for a browser that ties the end of the download to its frame.
        setTimeout(() => frame.remove(), 60_000)
    })
}

const encodeRfc5987 = (s: string) =>
    encodeURIComponent(s).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`)
