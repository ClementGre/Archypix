import {useEffect, useMemo, useRef, useState} from 'react'
import {toast} from 'sonner'
import {useEditExif, useOverrideExif, useReextractExif, useRetryExifSync, useRevertExifToFile} from '@/hooks/usePictureEdit'
import {apiErrorMessage} from '@/api/client'
import type {GpsValue} from '@/components/photos/detail/GpsPickerPopover'
import type {ExifEditMode, ExifField, ExifOverrides, PictureDetail} from '@/lib/types'

export interface ExifDraft {
    captured_at: string // "YYYY-MM-DDTHH:MM:SS" or ''
    gps_lat: string
    gps_lng: string
    gps_alt: string
    gps_accuracy_m: string
    orientation: string
    camera_brand: string
    camera_model: string
    focal_length_mm: string
    f_number: string
    iso_speed: string
    exposure_time_num: string
    exposure_time_den: string
}

/** The keys the GPS popover edits together (the location group plus its accuracy). */
export const GPS_KEYS = ['gps_lat', 'gps_lng', 'gps_alt', 'gps_accuracy_m'] as const

function buildInitial(picture: PictureDetail): ExifDraft {
    const e = picture.exif_data ?? {}
    const str = (key: string) => (e[key] != null ? String(e[key]) : '')
    return {
        captured_at: picture.captured_at ?? '',
        gps_lat: picture.gps_lat != null ? String(picture.gps_lat) : '',
        gps_lng: picture.gps_lng != null ? String(picture.gps_lng) : '',
        gps_alt: picture.gps_alt != null ? String(picture.gps_alt) : '',
        gps_accuracy_m: picture.gps_accuracy_m != null ? String(picture.gps_accuracy_m) : '',
        orientation: picture.orientation != null ? String(picture.orientation) : '',
        camera_brand: str('camera_brand'),
        camera_model: str('camera_model'),
        focal_length_mm: str('focal_length_mm'),
        f_number: str('f_number'),
        iso_speed: str('iso_speed'),
        exposure_time_num: str('exposure_time_num'),
        exposure_time_den: str('exposure_time_den'),
    }
}

const EMPTY_DRAFT: ExifDraft = {
    captured_at: '', gps_lat: '', gps_lng: '', gps_alt: '', gps_accuracy_m: '', orientation: '',
    camera_brand: '', camera_model: '', focal_length_mm: '', f_number: '', iso_speed: '',
    exposure_time_num: '', exposure_time_den: '',
}

/**
 * A sparse EXIF snapshot (`exif_origin` — the owner-authoritative values a recipient's overrides sit
 * on top of; or `file_exif` — what the physical file holds) read as draft strings. This is what the
 * matching per-field revert restores. `missing` is used when the picture carries no such snapshot —
 * empty for `file_exif` (a file with no EXIF at all reverts the field to nothing), the effective
 * draft for `exif_origin` (defensive: an override always has an origin behind it).
 */
function buildSnapshotDraft(snapshot: Record<string, unknown> | null, missing: ExifDraft): ExifDraft {
    if (!snapshot) return missing
    const str = (key: keyof ExifDraft) => (snapshot[key] != null ? String(snapshot[key]) : '')
    return {
        captured_at: str('captured_at'),
        gps_lat: str('gps_lat'),
        gps_lng: str('gps_lng'),
        gps_alt: str('gps_alt'),
        gps_accuracy_m: str('gps_accuracy_m'),
        orientation: str('orientation'),
        camera_brand: str('camera_brand'),
        camera_model: str('camera_model'),
        focal_length_mm: str('focal_length_mm'),
        f_number: str('f_number'),
        iso_speed: str('iso_speed'),
        exposure_time_num: str('exposure_time_num'),
        exposure_time_den: str('exposure_time_den'),
    }
}

/** What a file read can differ by without lacking the value: the rounding of its tags. */
const FILE_TOLERANCE: Partial<Record<keyof ExifDraft, number>> = {
    gps_lat: 1e-4, gps_lng: 1e-4, gps_accuracy_m: 0.1, f_number: 0.1,
}

/** The stored fields that the file does not hold; same rules as the backend's `differing_from` (feature 31 §3.5). */
export function fieldsNotInFile(library: ExifDraft, file: ExifDraft): Set<keyof ExifDraft> {
    const seconds = (d: ExifDraft) => d.exposure_time_num === '' && d.exposure_time_den === ''
        ? null : Number(d.exposure_time_num) / Math.max(1, Number(d.exposure_time_den || 1))
    const comparable = (d: ExifDraft, k: keyof ExifDraft) => {
        if ((GPS_KEYS as readonly string[]).includes(k) && Number(d.gps_lat) === 0 && Number(d.gps_lng) === 0) return ''
        if (k === 'captured_at') return d[k].slice(0, 19)
        if (k === 'iso_speed' && Number(d[k]) === 0) return ''
        if (k === 'focal_length_mm' && d[k]) return String(Math.round(Number(d[k])))
        return d[k].trim()
    }
    const same = (k: keyof ExifDraft) => {
        if (k === 'exposure_time_num' || k === 'exposure_time_den') {
            const [a, b] = [seconds(library), seconds(file)]
            return a === null || b === null ? a === b : Math.abs(a - b) <= 0.2 * Math.max(a, b)
        }
        const [a, b] = [comparable(library, k), comparable(file, k)]
        const tolerance = FILE_TOLERANCE[k]
        return a === b || (!!tolerance && a !== '' && b !== '' && Math.abs(Number(a) - Number(b)) <= tolerance)
    }
    return new Set((Object.keys(EMPTY_DRAFT) as Array<keyof ExifDraft>).filter((k) => !same(k)))
}

function buildPayload(
    draft: ExifDraft,
    initial: ExifDraft,
    owned: boolean,
    // Fields queued for override removal: the draft shows the owner's value for them, which must not
    // be diffed back into `set` — they travel as `clear`, and the backend rejects a field in both.
    skip: Set<string>,
): { set?: Partial<ExifOverrides>; empty?: ExifField[]; clear?: ExifField[] } | null {
    const set: Partial<ExifOverrides> = {}
    // Emptying a field: an owned picture nulls its own column (`clear`); a received picture claims
    // the field as empty (`empty`) — a sticky override that shadows the owner's value with emptiness,
    // distinct from dropping the claim (which reveals the owner's value again — see removeOverride).
    const emptied: ExifField[] = []

    function diffText(key: ExifField, cur: string, ini: string) {
        if (skip.has(key) || cur === ini) return
        if (cur === '') {
            if (ini !== '') emptied.push(key)
        } else {
            (set as Record<string, unknown>)[key] = cur
        }
    }

    function diffNum(key: ExifField, cur: string, ini: string, toNum: (s: string) => number = Number) {
        if (skip.has(key) || cur === ini) return
        if (cur === '') {
            if (ini !== '') emptied.push(key)
        } else {
            (set as Record<string, unknown>)[key] = toNum(cur)
        }
    }

    diffText('captured_at', draft.captured_at, initial.captured_at) // already NaiveDateTime string
    diffNum('gps_lat', draft.gps_lat, initial.gps_lat)
    diffNum('gps_lng', draft.gps_lng, initial.gps_lng)
    diffNum('gps_alt', draft.gps_alt, initial.gps_alt, (s) => Math.round(Number(s)))
    // Centimetres: what the file's EXIF rational keeps, so the read-back matches (feature 36 §3).
    diffNum('gps_accuracy_m', draft.gps_accuracy_m, initial.gps_accuracy_m, (s) => Math.round(Number(s) * 100) / 100)
    // orientation is intentionally excluded — rotate buttons auto-commit it separately.
    diffText('camera_brand', draft.camera_brand, initial.camera_brand)
    diffText('camera_model', draft.camera_model, initial.camera_model)
    diffNum('focal_length_mm', draft.focal_length_mm, initial.focal_length_mm)
    diffNum('f_number', draft.f_number, initial.f_number)
    diffNum('iso_speed', draft.iso_speed, initial.iso_speed, (s) => Math.round(Number(s)))
    diffNum('exposure_time_num', draft.exposure_time_num, initial.exposure_time_num, (s) => Math.round(Number(s)))
    diffNum('exposure_time_den', draft.exposure_time_den, initial.exposure_time_den, (s) => Math.round(Number(s)))

    if (Object.keys(set).length === 0 && emptied.length === 0) return null
    return {
        ...(Object.keys(set).length > 0 ? {set} : {}),
        ...(emptied.length > 0 ? (owned ? {clear: emptied} : {empty: emptied}) : {}),
    }
}

// EXIF orientation rotation transition tables (1–8 per the EXIF spec).
const ROT_CW: Record<number, number> = {1: 6, 6: 3, 3: 8, 8: 1, 2: 7, 7: 4, 4: 5, 5: 2}
const ROT_CCW: Record<number, number> = {1: 8, 8: 3, 3: 6, 6: 1, 2: 5, 5: 4, 4: 7, 7: 2}

// Debounce window before a rotate click is committed to the backend, so a burst
// of clicks results in a single edit.
const ROTATE_COMMIT_DEBOUNCE_MS = 700

export function useExifDraft(picture: PictureDetail, opts?: { allowExifEdit?: boolean }) {
    // Whether the incoming share authorises proposing EXIF edits to the owner. Only meaningful for
    // received pictures; owned pictures always write through to their own file.
    const allowExifEdit = !!opts?.allowExifEdit
    const initialDraft = useMemo(
        () => buildInitial(picture),
        // re-seed when the persisted picture data changes (id + updated_at signature)
        // eslint-disable-next-line react-hooks/exhaustive-deps
        [picture.id, picture.updated_at],
    )

    const [draft, setDraft] = useState<ExifDraft>(initialDraft)
    // Received only: overrides the user has dropped in the UI but not saved yet. The draft already
    // shows the owner's value for these; Save turns them into a `clear` (see buildPayload's caller).
    const [pendingOverrideRemovals, setPendingOverrideRemovals] = useState<Set<string>>(new Set())

    // Adopt server state whenever the picture signature changes (e.g. after a save).
    const sig = `${picture.id}:${picture.updated_at}`
    const lastSig = useRef(sig)
    if (sig !== lastSig.current) {
        lastSig.current = sig
        setDraft(initialDraft)
        setPendingOverrideRemovals(new Set())
    }

    // Owned pictures edit their own EXIF (write-through + file reconcile); received pictures
    // get a recipient-local override (DB-only, no file reconcile). Both expose the same shape.
    const owned = picture.owner_username == null
    const ownedEdit = useEditExif(picture.id)
    const receivedOverride = useOverrideExif(picture.id)
    const retrySync = useRetryExifSync(picture.id)
    const revertToFile = useRevertExifToFile(picture.id)
    const reextract = useReextractExif(picture.id)
    const {mutation, syncing} = owned ? ownedEdit : receivedOverride
    const isSaving = mutation.isPending || syncing

    // For a received picture, the keys the recipient has claimed as sticky overrides
    // (sparse FullExif: promoted fields + flattened camera fields, snake-case keys).
    // Pending removals are excluded: the badge disappears as soon as the user clicks its ✕, so the
    // field reads as "will no longer be overridden" while the edit is still unsaved.
    const overriddenKeys = useMemo(() => {
        const keys = Object.keys(picture.local_exif_overrides ?? {})
        return new Set(keys.filter((k) => !pendingOverrideRemovals.has(k)))
    }, [picture.local_exif_overrides, pendingOverrideRemovals])

    // The owner's value per field, as draft strings — what dropping an override restores.
    const originDraft = useMemo(
        () => buildSnapshotDraft(picture.exif_origin, initialDraft),
        [picture.exif_origin, initialDraft],
    )

    // What the physical file holds (owned rows, feature 31) — the per-field revert target when a
    // write failed permanently.
    const fileDraft = useMemo(
        () => buildSnapshotDraft(picture.file_exif, EMPTY_DRAFT),
        [picture.file_exif],
    )
    // No snapshot at all: the file holds nothing, so there is nothing to revert *to* server-side —
    // `POST /exif/revert` 409s. Per-field reverts still work (they clear the field).
    const hasFileSnapshot = picture.file_exif != null

    // Attach the received-picture edit mode (owned edits ignore it). Rotation and the per-field
    // reset always stay a private local override; only an explicit Save can propose to the owner.
    const withMode = (
        body: { set?: Partial<ExifOverrides>; empty?: ExifField[]; clear?: ExifField[] },
        mode: ExifEditMode = 'local',
    ) => (owned ? body : {mode, ...body})

    // orientation is excluded from the manual dirty/save flow — rotate buttons commit it
    // automatically (see the debounce effect below).
    const dirtyKeys = useMemo(
        () =>
            (Object.keys(draft) as Array<keyof ExifDraft>).filter(
                (k) => k !== 'orientation' && draft[k] !== initialDraft[k],
            ),
        [draft, initialDraft],
    )
    const isDirty = dirtyKeys.length > 0 || pendingOverrideRemovals.size > 0

    // Auto-commit orientation after a debounce whenever a rotate click changes it. The ref gates
    // out non-rotate orientation changes (initial seed / re-seed after a save).
    const autoCommitOrientation = useRef(false)
    useEffect(() => {
        if (!autoCommitOrientation.current) return
        autoCommitOrientation.current = false
        const value = draft.orientation ? Math.round(Number(draft.orientation)) : null
        if (value == null) return
        const timer = setTimeout(() => {
            mutation.mutate(
                withMode({set: {orientation: value}}),
                {onError: (e) => toast.error('Could not rotate picture', {description: apiErrorMessage(e)})},
            )
        }, ROTATE_COMMIT_DEBOUNCE_MS)
        return () => clearTimeout(timer)
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [draft.orientation])

    // Typing in a field the user just dropped the override on re-claims it, so the queued removal
    // is dropped; `reset` likewise restores the saved (overridden) value.
    function cancelPendingRemoval(...keys: Array<keyof ExifDraft>) {
        setPendingOverrideRemovals((prev) => {
            if (!keys.some((k) => prev.has(k))) return prev
            const next = new Set(prev)
            keys.forEach((k) => next.delete(k))
            return next
        })
    }

    function set<K extends keyof ExifDraft>(key: K, value: ExifDraft[K]) {
        cancelPendingRemoval(key)
        setDraft((prev) => ({...prev, [key]: value}))
    }

    function setGps(v: GpsValue) {
        cancelPendingRemoval(...GPS_KEYS)
        setDraft((prev) => ({...prev, gps_lat: v.lat, gps_lng: v.lng, gps_alt: v.alt, gps_accuracy_m: v.accuracy}))
    }

    function reset(key: keyof ExifDraft) {
        cancelPendingRemoval(key)
        setDraft((prev) => ({...prev, [key]: initialDraft[key]}))
    }

    function resetGps() {
        cancelPendingRemoval(...GPS_KEYS)
        setDraft((prev) => ({...prev, ...Object.fromEntries(GPS_KEYS.map((k) => [k, initialDraft[k]]))}))
    }

    function rotate(direction: 'cw' | 'ccw') {
        autoCommitOrientation.current = true
        setDraft((prev) => {
            const current = prev.orientation ? Number(prev.orientation) : 1
            const valid = current >= 1 && current <= 8 ? current : 1
            const next = direction === 'cw' ? ROT_CW[valid] : ROT_CCW[valid]
            return {...prev, orientation: String(next)}
        })
    }

    // Save the pending edit. For received pictures `mode` chooses between a private local override
    // (default) and a proposal to the owner ('propose', only valid when the share authorises it).
    function save(mode: ExifEditMode = 'local') {
        const payload = buildPayload(draft, initialDraft, owned, pendingOverrideRemovals)
        // Queued override removals ride along as `clear` — distinct from an emptied field, which a
        // received picture sends as `empty` (a sticky claim of emptiness).
        const dropped = [...pendingOverrideRemovals] as ExifField[]
        if (!payload && dropped.length === 0) return
        const body = {...(payload ?? {})}
        if (dropped.length > 0) body.clear = [...(body.clear ?? []), ...dropped]
        mutation.mutate(withMode(body, mode), {
            onError: (e) => toast.error('Could not save EXIF', {description: apiErrorMessage(e)}),
        })
    }

    // Received-picture only: queue dropping one or more overrides so the owner's value flows through
    // again. Local until Save — the draft immediately shows the owner's value (`exif_origin`) and the
    // field reads as modified, like any other unsaved edit.
    function removeOverride(...fields: ExifField[]) {
        if (owned || fields.length === 0) return
        const keys = fields as Array<keyof ExifDraft>
        setDraft((prev) => {
            const next = {...prev}
            keys.forEach((k) => {
                next[k] = originDraft[k]
            })
            return next
        })
        setPendingOverrideRemovals((prev) => new Set([...prev, ...fields]))
    }

    // Owned-picture only: pull one or more fields back to what the file holds. Draft-only, like
    // `removeOverride` — Save writes it through as an ordinary edit. Distinct from `revertToFile`,
    // which resets the whole row server-side and clears `write_failed` without touching the file.
    function revertFieldsToFile(...fields: ExifField[]) {
        if (!owned || fields.length === 0) return
        const keys = fields as Array<keyof ExifDraft>
        setDraft((prev) => {
            const next = {...prev}
            keys.forEach((k) => {
                next[k] = fileDraft[k]
            })
            return next
        })
    }

    return {
        draft,
        initialDraft,
        originDraft,
        fileDraft,
        hasFileSnapshot,
        revertFieldsToFile,
        dirtyKeys,
        isDirty,
        isSaving,
        owned,
        allowExifEdit,
        overriddenKeys,
        set,
        setGps,
        reset,
        resetGps,
        rotate,
        save,
        removeOverride,
        retrySync: () => retrySync.mutation.mutate(),
        reverting: revertToFile.isPending,
        revertToFile: () => revertToFile.mutate(),
        retrying: retrySync.mutation.isPending || retrySync.syncing,
        reextract: () => reextract.mutation.mutate(),
        reextracting: reextract.mutation.isPending || reextract.extracting,
    }
}
