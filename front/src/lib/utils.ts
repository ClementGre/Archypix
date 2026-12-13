import {type ClassValue, clsx} from "clsx"
import {twMerge} from "tailwind-merge"
import type {PictureVariant} from "@/lib/types"
import {parseNaive} from "@/lib/fixDate"

export function cn(...inputs: ClassValue[]) {
    return twMerge(clsx(inputs))
}

/** Delete, or ⌘/Ctrl+Backspace: the keyboard shortcut that trashes the selection. */
export function isTrashShortcut(e: KeyboardEvent): boolean {
    return e.key === 'Delete' || ((e.metaKey || e.ctrlKey) && e.key === 'Backspace')
}

/** Clipboard write that reports failure instead of throwing. Every copy goes through it: plain-http
 *  origins have no `navigator.clipboard`, so it falls back to `execCommand('copy')`. */
export async function copyText(text: string): Promise<boolean> {
    try {
        await navigator.clipboard.writeText(text)
        return true
    } catch {
        return legacyCopy(text)
    }
}

function legacyCopy(text: string): boolean {
    const area = document.createElement('textarea')
    area.value = text
    area.setAttribute('readonly', '')
    area.style.cssText = 'position:fixed;top:0;left:0;opacity:0'
    // Inside an open modal dialog, focus outside it is trapped back: append where focus is.
    const host = document.activeElement?.closest('[role="dialog"]') ?? document.body
    host.appendChild(area)
    area.select()
    try {
        return document.execCommand('copy')
    } catch {
        return false
    } finally {
        area.remove()
    }
}

/** Random v4 UUID; `crypto.randomUUID` only exists in secure contexts (LAN self-hosts over http). */
export function uuid(): string {
    if (typeof crypto.randomUUID === 'function') return crypto.randomUUID()
    const b = crypto.getRandomValues(new Uint8Array(16))
    b[6] = (b[6] & 0x0f) | 0x40
    b[8] = (b[8] & 0x3f) | 0x80
    const h = Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('')
    return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`
}

// ── Thumbnails ─────────────────────────────────────────────────────────────────

/**
 * Pick a thumbnail variant (small=150, medium=500, large=1000 px tall — see worker
 * `THUMBNAIL_VARIANTS`) for an element displayed at `cssPx` CSS pixels tall. Sizing
 * is by logical pixels (no devicePixelRatio multiplier) to keep payloads light:
 * slight upscaling on hi-DPI screens is an accepted trade-off. Used by the grid
 * (zoom/row height) and sidebar; the lightbox always asks for `large`.
 */
export function variantForSize(cssPx: number): PictureVariant {
    if (cssPx <= 80) return 'small'
    if (cssPx <= 350) return 'medium'
    return 'large'
}

// ── Media (video/audio) ────────────────────────────────────────────────────────

/** A picture whose mime is a video — played inline rather than shown as an image. */
export function isVideoMime(mime: string | null | undefined): boolean {
    return !!mime && mime.toLowerCase().startsWith('video/')
}

/** A picture whose mime is audio — played in the audio-bar layout. */
export function isAudioMime(mime: string | null | undefined): boolean {
    return !!mime && mime.toLowerCase().startsWith('audio/')
}

/** Video or audio — rendered by the `MediaPlayer` instead of the image pipeline. */
export function isPlayableMedia(mime: string | null | undefined): boolean {
    return isVideoMime(mime) || isAudioMime(mime)
}

// ── Formatting ───────────────────────────────────────────────────────────────

/** Human-readable media duration (e.g. `1:05`, `1:02:03`). */
export function formatDuration(seconds: number | null | undefined): string {
    if (seconds == null || !isFinite(seconds) || seconds < 0) return '—'
    const total = Math.round(seconds)
    const h = Math.floor(total / 3600)
    const m = Math.floor((total % 3600) / 60)
    const s = total % 60
    const pad = (n: number) => String(n).padStart(2, '0')
    return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`
}

/** Human-readable byte size (e.g. `4.2 GB`). */
export function formatBytes(bytes: number | null | undefined): string {
    if (!bytes) return '—'
    const units = ['B', 'KB', 'MB', 'GB', 'TB']
    let n = bytes
    let i = 0
    while (n >= 1024 && i < units.length - 1) {
        n /= 1024
        i++
    }
    return `${n.toFixed(n < 10 && i > 0 ? 1 : 0)} ${units[i]}`
}

/**
 * Format a server timestamp in the user's local timezone. Timestamps that carry
 * no timezone offset are assumed to be UTC (the backend stores them as UTC).
 */
export function formatDateTime(iso: string | null | undefined): string {
    if (!iso) return '—'
    // Append `Z` when the value has a date+time but no explicit timezone, so it is
    // parsed as UTC rather than the browser's local time.
    const hasTz = /[zZ]$|[+-]\d{2}:?\d{2}$/.test(iso)
    const normalized = !hasTz && iso.includes('T') ? `${iso}Z` : iso
    const d = new Date(normalized)
    if (Number.isNaN(d.getTime())) return '—'
    return d.toLocaleString(undefined, {
        year: 'numeric',
        month: 'short',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
    })
}

/** `2026-08-01` + `2026-08-14` → "Aug 1 – 14"; a single day collapses to one label. Capture ranges
 *  are wall-clock, like the grouping buckets, so they are never shifted to local. */
export function formatRange(from: string | null, to: string | null): string | null {
    if (!from && !to) return null
    const fmt = (iso: string, withYear: boolean) =>
        parseNaive(iso.replace(' ', 'T')).date.toLocaleDateString(undefined, {
            month: 'short',
            day: 'numeric',
            ...(withYear ? {year: 'numeric'} : {}),
        })
    if (!from || !to) return fmt((from ?? to)!, true)
    const sameDay = from.slice(0, 10) === to.slice(0, 10)
    if (sameDay) return fmt(from, true)
    const sameYear = from.slice(0, 4) === to.slice(0, 4)
    return `${fmt(from, !sameYear)} – ${fmt(to, true)}`
}

// ── Tag paths ────────────────────────────────────────────────────────────────
// Wire form (ltree, dot-separated): `Photos.Travel.Alps`
// Display form (slash-separated, leading slash): `/Photos/Travel/Alps`
// Special label encoding used by the backend for share identities:
//   `alice@ex.com` ⇄ `alice_AT_ex_DOT_com`

const PROTECTED_PREFIX = 'SharedToMe'

function decodeLabel(label: string): string {
    return label.replace(/_AT_/g, '@').replace(/_DOT_/g, '.')
}

function encodeLabel(label: string): string {
    return label.replace(/@/g, '_AT_').replace(/\./g, '_DOT_')
}

export const TagPath = {
    /** Wire (`Photos.Travel.Alps`) → display (`/Photos/Travel/Alps`). */
    toDisplay(wire: string): string {
        if (!wire) return ''
        return '/' + wire.split('.').map(decodeLabel).join('/')
    },

    /** Display (`/Photos/Travel/Alps`) → wire (`Photos.Travel.Alps`). */
    toWire(display: string): string {
        const trimmed = display.replace(/^\/+/, '').replace(/\/+$/, '')
        if (!trimmed) return ''
        return trimmed
            .split('/')
            .filter(Boolean)
            .map(encodeLabel)
            .join('.')
    },

    /** Decoded label segments of a wire path. */
    segments(wire: string): string[] {
        return wire ? wire.split('.').map(decodeLabel) : []
    },

    /** Deepest (leaf) decoded label of a wire path. */
    leaf(wire: string): string {
        const parts = wire.split('.')
        return decodeLabel(parts[parts.length - 1] ?? '')
    },

    /** Wire path of the parent, or `null` at the top level. */
    parent(wire: string): string | null {
        const cut = wire.lastIndexOf('.')
        return cut < 0 ? null : wire.slice(0, cut)
    },

    /** Coerce free text into a valid ltree label — the client twin of the backend's
     *  `TagPath::slugify_label`, so `Vietnam 🇻🇳 2024` mints `Vietnam_2024` (feature 34 §5). */
    slugify(raw: string): string {
        let out = ''
        let prevUnderscore = false
        for (const ch of raw.normalize('NFD').replace(/[̀-ͯ]/g, '')) {
            if (/[A-Za-z0-9_]/.test(ch)) {
                out += ch
                prevUnderscore = ch === '_'
            } else if (!prevUnderscore) {
                out += '_'
                prevUnderscore = true
            }
        }
        return out.replace(/^_+|_+$/g, '') || 'untitled'
    },

    /**
     * Auto-fixable typos in display-form path input: accents stripped, spaces / `-` → `_`,
     * `.` / `\` → `/` (the display-form delimiter). Characters that cannot be mapped are kept
     * verbatim so `invalidChars` can flag them.
     */
    sanitize(raw: string): { clean: string; replaced: string[] } {
        const replaced: string[] = []
        let s = raw.normalize('NFD').replace(/[̀-ͯ]/g, '')
        if (s !== raw) replaced.push('Accents are removed')
        if (/[ \-]/.test(s)) {
            s = s.replace(/[ \-]+/g, '_')
            replaced.push('Spaces and “-” become “_”')
        }
        if (/[.\\]/.test(s)) {
            s = s.replace(/[.\\]+/g, '/')
            replaced.push('“.” and “\\” become “/”')
        }
        return {clean: s, replaced}
    },

    /** Distinct characters still invalid after `sanitize` — a path field blocks on these. */
    invalidChars(raw: string): string[] {
        const set = new Set<string>()
        for (const ch of TagPath.sanitize(raw).clean) if (!/[A-Za-z0-9_/]/.test(ch)) set.add(ch)
        return [...set]
    },

    /** Free display-form text (`/Era/Vietnam 🇻🇳 2024`) → a wire path, each segment slugified. This
     *  is the create path: unlike `toWire` it accepts anything, because the typed text becomes the
     *  display name and only the slug becomes the identity (§5). */
    toWireSlug(display: string): string {
        return display
            .split('/')
            .map((s) => s.trim())
            .filter(Boolean)
            .map(TagPath.slugify)
            .join('.')
    },

    /** True if the wire path is under the reserved `SharedToMe` subtree. */
    isProtected(wire: string): boolean {
        return wire === PROTECTED_PREFIX || wire.startsWith(`${PROTECTED_PREFIX}.`)
    },
}

/** `values` with a still-typed chip appended (a Save sends what is being typed too). */
export function withPendingChip(values: string[], pending: string, normalize = (s: string) => s.trim()): string[] {
    const v = pending.trim() && normalize(pending)
    return v && !values.includes(v) ? [...values, v] : values
}
