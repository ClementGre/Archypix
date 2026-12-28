// The inverse of a single-photo EXIF edit (feature 47 §4).

import type {ExifEditMode, ExifField, ExifOverrides, PictureDetail} from '@/lib/types'

/** One edit, owned or received: `empty` and `mode` are for received photos only. */
export interface ExifEdit {
    mode?: ExifEditMode
    set?: Partial<ExifOverrides>
    empty?: ExifField[]
    clear?: ExifField[]
}

const LOCATION: ExifField[] = ['gps_lat', 'gps_lng', 'gps_alt']
const GPS: ExifField[] = [...LOCATION, 'gps_accuracy_m']
const PROMOTED = new Set<ExifField>([...GPS, 'captured_at', 'orientation'])

const touched = (edit: ExifEdit): ExifField[] => {
    const fields = [...Object.keys(edit.set ?? {}), ...(edit.empty ?? []), ...(edit.clear ?? [])] as ExifField[]
    // The backend clears a location as a whole.
    return [...new Set(fields.some((f) => GPS.includes(f)) ? [...fields, ...GPS] : fields)]
}

/** The edits that bring back what `picture` held before `edit`, to send in order. */
export function inverseExifEdits(picture: PictureDetail, edit: ExifEdit): ExifEdit[] {
    const owned = picture.owner_username == null
    const claims = picture.local_exif_overrides ?? {}
    const set: Record<string, unknown> = {}
    const empty: ExifField[] = []
    const clear: ExifField[] = []
    for (const field of touched(edit)) {
        const before = !owned ? claims[field]
            : PROMOTED.has(field) ? picture[field as keyof PictureDetail] : picture.exif_data?.[field]
        if (before != null) set[field] = before
        else if (!owned && field in claims) empty.push(field)
        else clear.push(field)
    }
    const parts: ExifEdit[] = [
        ...(clear.length ? [{clear}] : []),
        ...(empty.length ? [{empty}] : []),
        ...(Object.keys(set).length ? [{set: set as Partial<ExifOverrides>}] : []),
    ]
    // Clearing one coordinate clears them all, so what must stay is set after.
    const split = [...clear, ...empty].some((f) => LOCATION.includes(f)) && parts.filter((p) =>
        [...Object.keys(p.set ?? {}), ...(p.empty ?? []), ...(p.clear ?? [])].some((f) => GPS.includes(f as ExifField))).length > 1
    const edits = split ? parts : [Object.assign({}, ...parts) as ExifEdit]
    return owned ? edits : edits.map((e) => ({mode: 'local', ...e}))
}

/** What the edit did, for the status bar. */
export function describeExifEdit(edit: ExifEdit): string {
    const fields = [...Object.keys(edit.set ?? {}), ...(edit.empty ?? []), ...(edit.clear ?? [])] as ExifField[]
    if (fields.every((f) => f === 'orientation')) return 'Photo rotated'
    if (fields.every((f) => f === 'captured_at')) return 'Date changed'
    if (fields.every((f) => GPS.includes(f))) return 'Location changed'
    return 'Details changed'
}
