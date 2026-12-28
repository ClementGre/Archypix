import {useCallback} from 'react'
import {useQueryClient} from '@tanstack/react-query'
import {recordExifEdit, sendExifEdit} from '@/hooks/usePictureEdit'
import type {ExifEdit} from '@/lib/exifUndo'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import type {GpsResult} from '@/lib/gpsInterpolation'
import type {ExifEditMode, ExifField, ExifOverrides, PictureDetail} from '@/lib/types'

/**
 * A GPS or capture-date value to write onto a target (feature 30 §11). A `null` accuracy removes the
 * target's stale one: it described the old location (feature 36 §4).
 */
export interface FixValue {
    gps_lat?: number
    gps_lng?: number
    gps_alt?: number | null
    gps_accuracy_m?: number | null
    captured_at?: string
}

/** Received-picture apply mode: a private local override, or a propose-to-owner edit (§9). */
export type FixReceivedMode = ExifEditMode

/** The fix value for a derived GPS point, carrying its suggested accuracy (feature 36 §4). */
export function gpsFixValue(g: GpsResult): FixValue {
    return {gps_lat: g.lat, gps_lng: g.lng, gps_alt: g.alt, gps_accuracy_m: g.accuracyM}
}

function toEdit(value: FixValue, owned: boolean, receivedMode: FixReceivedMode): ExifEdit | null {
    const set: Partial<ExifOverrides> = {}
    const unset: ExifField[] = []
    if (value.captured_at != null) set.captured_at = value.captured_at
    if (value.gps_lat != null && value.gps_lng != null) {
        set.gps_lat = value.gps_lat
        set.gps_lng = value.gps_lng
        if (value.gps_alt != null) set.gps_alt = value.gps_alt
        // Accuracy is outside the backend's coordinate coupling, so it alone can be dropped here.
        if (value.gps_accuracy_m != null) set.gps_accuracy_m = value.gps_accuracy_m
        else unset.push('gps_accuracy_m')
    }
    if (Object.keys(set).length === 0) return null
    return owned ? {set, clear: unset} : {mode: receivedMode, set, empty: unset}
}

/**
 * Write a fix value onto one picture, routing per type (feature 30 §9/§11): owned →
 * write-through (`POST /pictures/{id}/edit`); received → `POST /pictures/{id}/exif` with the batch's
 * `local | propose` mode. Bulk is this call looped by the caller (per-row progress), so the backend
 * handles the multi-share / multi-owner fan-out itself. Callers invalidate once via `invalidate()`.
 */
export function useFixApply() {
    const queryClient = useQueryClient()

    const applyOne = useCallback(
        async (id: string, owned: boolean, value: FixValue, receivedMode: FixReceivedMode) => {
            const edit = toEdit(value, owned, receivedMode)
            if (edit) await sendExifEdit(id, owned, edit)
        },
        [],
    )

    const invalidate = useCallback(() => invalidatePicturesAndTags(queryClient), [queryClient])

    /** The single-photo panels: reported in the status bar, and undoable. */
    const applyTo = useCallback(
        async (picture: PictureDetail, value: FixValue, receivedMode: FixReceivedMode) => {
            const owned = picture.owner_username == null
            const edit = toEdit(value, owned, receivedMode)
            if (!edit) return
            await sendExifEdit(picture.id, owned, edit)
            invalidate()
            recordExifEdit(queryClient, picture, edit)
        },
        [invalidate, queryClient],
    )

    return {applyOne, applyTo, invalidate}
}
