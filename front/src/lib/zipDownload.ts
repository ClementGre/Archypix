// Fetches originals from their presigned URLs and zips them as they arrive (feature 46 §5).
import axios from 'axios'
import {makeZip} from 'client-zip'
import type {DownloadFile} from '@/lib/types'

/** Where the files come from: the user's library, or a public share. */
export interface DownloadSource {
    files: () => Promise<DownloadFile[]>
    /** Presigned originals by id; one that cannot be fetched is absent. */
    urls: (ids: string[]) => Promise<Record<string, string>>
}

export interface ZipEntry {
    file: DownloadFile
    name: string
}

export interface Failure {
    name: string
    reason: string
}

export interface ZipProgress {
    onBytes: (bytes: number) => void
    onFile: () => void
    onFailure: (failure: Failure) => void
}

/** Presigned URLs live at least 10 minutes: asked in small batches, and again once older than this. */
const URL_BATCH = 50
const URL_MAX_AGE_MS = 5 * 60_000
/** A file up to this size is held in memory, fetched ahead and retried whole; a larger one is streamed. */
const BUFFER_MAX = 32 * 1024 ** 2
const AHEAD = 4
const RETRY_DELAYS_MS = [1_000, 4_000, 10_000]
/** How many times in a row a stream may break without having advanced. */
const MAX_STALLS = 3

const EXTENSIONS: Record<string, string> = {'image/jpeg': 'jpg', 'video/quicktime': 'mov', 'image/svg+xml': 'svg'}

/** A name every system accepts. */
export const safeFileName = (name: string) =>
    // eslint-disable-next-line no-control-regex
    name.replace(/[\u0000-\u001f\u007f<>:"/\\|?*]/g, '_').replace(/[. ]+$/, '').trim()

/** One distinct name per file, whatever the system's case sensitivity: `IMG_1.jpg`, `IMG_1 (2).jpg`. */
export function nameEntries(files: DownloadFile[]): ZipEntry[] {
    const taken = new Set<string>()
    return files.map((file) => {
        const base = safeFileName(file.filename ?? '') || fallbackName(file)
        const dot = base.lastIndexOf('.')
        const [stem, ext] = dot > 0 ? [base.slice(0, dot), base.slice(dot)] : [base, '']
        let name = base
        for (let n = 2; taken.has(name.toLowerCase()); n++) name = `${stem} (${n})${ext}`
        taken.add(name.toLowerCase())
        return {file, name}
    })
}

function fallbackName({id, mime_type}: DownloadFile): string {
    const ext = mime_type && (EXTENSIONS[mime_type] ?? mime_type.split('/')[1])
    return `photo-${id.slice(0, 8)}${ext ? `.${ext}` : ''}`
}

/** Cut `entries` so that each part holds at most `maxBytes` (one larger file is a part of its own). */
export function splitEntries(entries: ZipEntry[], maxBytes: number): ZipEntry[][] {
    const parts: ZipEntry[][] = [[]]
    let bytes = 0
    for (const entry of entries) {
        const size = entry.file.file_size ?? 0
        if (bytes + size > maxBytes && parts[parts.length - 1].length > 0) {
            parts.push([])
            bytes = 0
        }
        parts[parts.length - 1].push(entry)
        bytes += size
    }
    return parts
}

/** The zip of `entries`. A file that cannot be fetched is left out and listed in a text file at the end. */
export function zipStream(
    entries: ZipEntry[], source: DownloadSource, progress: ZipProgress, signal: AbortSignal,
): ReadableStream<Uint8Array> {
    return makeZip(zipInputs(entries, new Fetcher(entries, source, signal), progress))
}

type Loaded = { data: ArrayBuffer } | { stream: Response } | { failed: string } | { fatal: unknown }

async function* zipInputs(entries: ZipEntry[], fetcher: Fetcher, progress: ZipProgress) {
    const failures: Failure[] = []
    const fail = (failure: Failure) => {
        failures.push(failure)
        progress.onFailure(failure)
    }
    const ahead = new Map<number, Promise<Loaded>>()
    for (let i = 0; i < entries.length; i++) {
        for (let j = i; j < Math.min(i + AHEAD, entries.length); j++) {
            const size = entries[j].file.file_size
            if (!ahead.has(j) && (j === i || (size !== null && size <= BUFFER_MAX))) ahead.set(j, fetcher.load(j))
        }
        const loaded = await ahead.get(i)!
        ahead.delete(i)
        const {file, name} = entries[i]
        const meta = {name, lastModified: fileDate(file.captured_at)}
        if ('fatal' in loaded) throw loaded.fatal
        if ('failed' in loaded) {
            fail({name, reason: loaded.failed})
            progress.onBytes(file.file_size ?? 0)
        } else if ('data' in loaded) {
            yield {...meta, input: loaded.data}
            progress.onBytes(loaded.data.byteLength)
        } else {
            yield {...meta, input: fetcher.stream(i, loaded.stream, progress.onBytes, (reason) => fail({name, reason}))}
        }
        progress.onFile()
    }
    if (failures.length) {
        const list = failures.map((f) => `${f.name}: ${f.reason}`).join('\r\n')
        yield {name: '_missing files.txt', input: `These files could not be downloaded:\r\n\r\n${list}\r\n`}
    }
}

/** The capture date as the file's; zip dates start in 1980. */
function fileDate(capturedAt: string | null): Date | undefined {
    if (!capturedAt) return undefined
    const date = new Date(capturedAt)
    return date.getFullYear() < 1980 ? new Date(1980, 0, 1) : date
}

/** Not worth another try. */
class Unavailable extends Error {}

/** The list of URLs itself could not be had: nothing else will work either. */
class Fatal extends Error {
    constructor(cause: unknown) {
        super('fatal', {cause})
    }
}

class Fetcher {
    private readonly entries: ZipEntry[]
    private readonly source: DownloadSource
    private readonly signal: AbortSignal
    private readonly batches = new Map<number, { at: number; urls: Promise<Record<string, string>> }>()

    constructor(entries: ZipEntry[], source: DownloadSource, signal: AbortSignal) {
        this.entries = entries
        this.source = source
        this.signal = signal
    }

    /** Never rejects, as it may settle long before it is looked at. */
    async load(i: number): Promise<Loaded> {
        try {
            return await this.retrying(async () => {
                const res = await this.request(i, 0)
                if (Number(res.headers.get('content-length') ?? Infinity) > BUFFER_MAX) return {stream: res}
                return {data: await res.arrayBuffer()}
            })
        } catch (e) {
            if (e instanceof Fatal) return {fatal: e.cause}
            if (this.signal.aborted) return {fatal: this.signal.reason}
            return {failed: e instanceof Unavailable ? e.message : 'the download kept failing'}
        }
    }

    /** The body of `first`, resumed where it stopped when the connection breaks. */
    async* stream(i: number, first: Response, onBytes: (n: number) => void, onIncomplete: (reason: string) => void) {
        const total = Number(first.headers.get('content-length') ?? NaN)
        const etag = first.headers.get('etag')
        let res = first
        let offset = 0
        for (let stalls = 0; stalls < MAX_STALLS; stalls++) {
            const reader = res.body!.getReader()
            try {
                for (;;) {
                    const {done, value} = await reader.read()
                    if (done) break
                    offset += value.byteLength
                    stalls = 0
                    onBytes(value.byteLength)
                    yield value
                }
                if (Number.isNaN(total) || offset === total) return
            } catch (e) {
                if (this.signal.aborted) throw e
            } finally {
                void reader.cancel().catch(() => {})
            }
            try {
                res = await this.retrying(() => this.request(i, offset))
            } catch (e) {
                if (e instanceof Fatal) throw e.cause
                if (this.signal.aborted) throw e
                break
            }
            // The original was replaced meanwhile: its end does not belong to the beginning already written.
            if (Number(res.headers.get('content-length')) !== total - offset || res.headers.get('etag') !== etag) {
                void res.body?.cancel()
                break
            }
        }
        onIncomplete('incomplete, the download was interrupted')
        onBytes(Math.max(0, (total || 0) - offset))
    }

    private async request(i: number, offset: number): Promise<Response> {
        const url = (await this.urls(i))[this.entries[i].file.id]
        if (!url) throw new Unavailable('not available from its owner')
        const res = await fetch(url, {
            // A presigned URL may be cached from an <img>, without CORS headers (see `saveUrlAs`).
            cache: 'no-store',
            signal: this.signal,
            headers: offset ? {Range: `bytes=${offset}-`} : undefined,
        })
        if (res.status === (offset ? 206 : 200)) return res
        void res.body?.cancel()
        if (res.status === 404) throw new Unavailable('the file is missing')
        throw new Error(`HTTP ${res.status}`)
    }

    private urls(i: number): Promise<Record<string, string>> {
        const batch = Math.floor(i / URL_BATCH)
        const known = this.batches.get(batch)
        if (known && Date.now() - known.at < URL_MAX_AGE_MS) return known.urls
        const ids = this.entries.slice(batch * URL_BATCH, (batch + 1) * URL_BATCH).map((e) => e.file.id)
        const urls = this.retrying(() => this.source.urls(ids), isTransient).catch((e) => {
            throw new Fatal(e)
        })
        this.batches.set(batch, {at: Date.now(), urls})
        return urls
    }

    private async retrying<T>(
        attempt: () => Promise<T>,
        retriable = (e: unknown) => !(e instanceof Unavailable || e instanceof Fatal),
    ): Promise<T> {
        for (const delay of RETRY_DELAYS_MS) {
            try {
                return await attempt()
            } catch (e) {
                if (this.signal.aborted || !retriable(e)) throw e
            }
            await sleep(delay, this.signal)
            await online(this.signal)
        }
        return attempt()
    }
}

function isTransient(e: unknown): boolean {
    if (!axios.isAxiosError(e)) return false
    const status = e.response?.status
    return status === undefined || status === 429 || status >= 500
}

function sleep(ms: number, signal: AbortSignal): Promise<void> {
    return new Promise((resolve, reject) => {
        const timer = setTimeout(resolve, ms)
        signal.addEventListener('abort', () => {
            clearTimeout(timer)
            reject(signal.reason)
        }, {once: true})
    })
}

/** Waits out a lost connection, which would otherwise fail every remaining file. */
function online(signal: AbortSignal): Promise<void> {
    if (navigator.onLine) return Promise.resolve()
    return new Promise((resolve, reject) => {
        window.addEventListener('online', () => resolve(), {once: true})
        signal.addEventListener('abort', () => reject(signal.reason), {once: true})
    })
}
