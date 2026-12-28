import {useState} from 'react'
import {type QueryClient, useMutation, useQueryClient} from '@tanstack/react-query'
import {toast} from 'sonner'
import {
    batchRestore,
    batchTrash,
    copyPicture,
    editPicture,
    editReceivedExif,
    getJob,
    reextractExif,
    resyncExif,
    revertExifToFile,
    setCreator,
} from '@/api/pictures'
import {apiErrorMessage, errorStatus} from '@/api/client'
import {describeExifEdit, type ExifEdit, inverseExifEdits} from '@/lib/exifUndo'
import {invalidatePictures, invalidatePicturesAndTags, invalidateStorageDebounced, removePicturesFromLists} from '@/lib/invalidation'
import {queryKeys} from '@/lib/constants'
import {photoCount} from '@/lib/utils'
import {notify} from '@/stores/history'
import type {EditPictureResponse, PictureDetail, PictureSelection, SetCreatorResponse} from '@/lib/types'

/** A one-photo edit, to the file it owns or as the recipient's own values. */
export const sendExifEdit = (id: string, owned: boolean, {set, clear, ...received}: ExifEdit) =>
    owned ? editPicture(id, {set, clear}) : editReceivedExif(id, {...received, set, clear})

/** Report an applied edit, with its undo; `picture` is what it was before. */
export function recordExifEdit(qc: QueryClient, picture: PictureDetail, edit: ExifEdit): void {
    if (edit.mode === 'propose') return notify('Suggested to the owner, who will apply it shortly')
    const send = async (edits: ExifEdit[]) => {
        for (const e of edits) await sendExifEdit(picture.id, picture.owner_username == null, e)
        invalidatePicturesAndTags(qc)
    }
    const what = describeExifEdit(edit)
    notify(picture.filename ? `${what}: ${picture.filename}` : what, {
        undo: () => send(inverseExifEdits(picture, edit)),
        redo: () => send([edit]),
    })
}

const POLL_DELAYS_MS = [1000, 2000, 4000, 8000, 15000]

async function pollUntilDone(jobId: string): Promise<void> {
    for (const delay of POLL_DELAYS_MS) {
        await new Promise<void>((resolve) => setTimeout(resolve, delay))
        const job = await getJob(jobId)
        if (job.status === 'completed') return
        if (job.status === 'failed') {
            throw new Error(job.error_message ?? 'EXIF reconciliation failed')
        }
        // still pending/processing — continue loop
    }
    // Timed out (~30 s total), give up silently; file may reconcile later
}

export function useEditExif(picture: PictureDetail) {
    const queryClient = useQueryClient()
    const [syncing, setSyncing] = useState(false)

    const mutation = useMutation({
        mutationFn: async (body: ExifEdit) => {
            const res = await editPicture(picture.id, body)
            recordExifEdit(queryClient, picture, body)
            return res
        },

        onSuccess: async (res: EditPictureResponse) => {
            // A metadata (EXIF) edit is a pipeline event: rules/segments can (re)assign tag
            invalidatePicturesAndTags(queryClient)

            if (res.exif_sync_status === 'pending' && res.job_id) {
                setSyncing(true)
                try {
                    await pollUntilDone(res.job_id)
                    // File is now reconciled: refresh pictures again.
                    invalidatePictures(queryClient)
                } catch (err) {
                    toast.error('EXIF file sync failed', {description: apiErrorMessage(err)})
                } finally {
                    setSyncing(false)
                }
            }
        },

        onError: (error: unknown) => {
            toast.error('Could not save EXIF', {description: apiErrorMessage(error)})
        },
    })

    return {mutation, syncing}
}

export function useRetryExifSync(pictureId: string) {
    const queryClient = useQueryClient()
    const [syncing, setSyncing] = useState(false)
    const mutation = useMutation({
        mutationFn: () => resyncExif(pictureId),
        onSuccess: async (job) => {
            setSyncing(true)
            try {
                await pollUntilDone(job.id)
                invalidatePictures(queryClient)
            } catch (err) {
                toast.error('EXIF file sync failed', {description: apiErrorMessage(err)})
            } finally {
                setSyncing(false)
            }
        },
        onError: (error: unknown) => {
            toast.error('Could not retry EXIF sync', {description: apiErrorMessage(error)})
        },
    })
    return {mutation, syncing}
}

/**
 * Re-read the file's EXIF into the row (feature 33 §8). Unlike {@link useRetryExifSync} this pushes
 * the *file* into the DB, so it 409s on a row whose edits have not reached the file yet.
 */
export function useReextractExif(pictureId: string) {
    const queryClient = useQueryClient()
    const [extracting, setExtracting] = useState(false)
    const mutation = useMutation({
        mutationFn: () => reextractExif(pictureId),
        onSuccess: async (job) => {
            setExtracting(true)
            try {
                await pollUntilDone(job.id)
                invalidatePictures(queryClient)
            } catch (err) {
                toast.error('EXIF re-extraction failed', {description: apiErrorMessage(err)})
            } finally {
                setExtracting(false)
            }
        },
        onError: (error: unknown) => {
            toast.error('Could not re-extract EXIF', {
                description: errorStatus(error) === 409
                    ? 'The file is already being read, or it lacks an edit of yours that reading it would undo: write the edit to the file or revert it first.'
                    : apiErrorMessage(error),
            })
        },
    })
    return {mutation, extracting}
}

export function useRevertExifToFile(pictureId: string) {
    const queryClient = useQueryClient()
    return useMutation({
        mutationFn: () => revertExifToFile(pictureId),
        onSuccess: () => {
            invalidatePicturesAndTags(queryClient)
        },
        onError: (error: unknown) => {
            toast.error('Could not revert EXIF', {description: apiErrorMessage(error)})
        },
    })
}

/**
 * EXIF edit for a **received** picture (feature 10). Supports both modes of
 * `POST /pictures/{id}/exif`:
 *
 * - `local` — a recipient-local override (DB-only, no file reconcile / job poll).
 * - `propose` — propose to the owner; the authoritative value arrives later via re-announce.
 *
 * Mirrors {@link useEditExif}'s `{mutation, syncing}` interface (`syncing` always false) so
 * {@link useExifDraft} can treat owned edits and received edits uniformly.
 */
export function useOverrideExif(picture: PictureDetail) {
    const queryClient = useQueryClient()

    const mutation = useMutation({
        mutationFn: async (body: ExifEdit) => {
            await editReceivedExif(picture.id, body)
            recordExifEdit(queryClient, picture, body)
        },
        // A local override changes captured_at/GPS/… which can re-fire pipeline on the recipient's pictures
        onSuccess: () => invalidatePicturesAndTags(queryClient),
        onError: (error: unknown) => {
            toast.error('Could not save EXIF', {description: apiErrorMessage(error)})
        },
    })

    return {mutation, syncing: false}
}

/**
 * Set a picture's **creator** credit (feature 26). Owned pictures write the authoritative `creator`
 * (which re-announces to recipients); received pictures write the recipient-local override. On
 * success we patch the detail cache for instant feedback and invalidate `['pictures']` so the list
 * `creator` projection reconciles.
 */
export function useSetCreator(picture: PictureDetail) {
    const queryClient = useQueryClient()
    const owned = picture.owner_username == null
    const send = async (value: string | null) => {
        const res: SetCreatorResponse = await setCreator(picture.id, owned ? {value} : {value, mode: 'local'})
        queryClient.setQueryData<PictureDetail>(queryKeys.picture(picture.id), (old) =>
            old
                ? {
                    ...old,
                    creator: res.creator,
                    creator_origin: res.creator_origin,
                    creator_value: res.creator_value,
                    creator_override: res.creator_override,
                    updated_at: res.updated_at,
                }
                : old,
        )
        invalidatePictures(queryClient)
    }
    return useMutation({
        mutationFn: async (value: string | null) => {
            const before = owned ? picture.creator_value : picture.creator_override
            await send(value)
            const text = picture.filename ? `Creator changed: ${picture.filename}` : 'Creator changed'
            // `#` credits are system-owned: the backend refuses to write one back (feature 27).
            notify(text, before?.startsWith('#') ? undefined : {undo: () => send(before), redo: () => send(value)})
        },
        onError: (error: unknown) => toast.error('Could not update creator', {description: apiErrorMessage(error)}),
    })
}

/** Trash and restore a selection; each undoes the other, on the photos that really changed state. */
export function useTrashMutations() {
    const queryClient = useQueryClient()

    const send = async (toTrash: boolean, selection: PictureSelection) => {
        const {picture_ids} = await (toTrash ? batchTrash : batchRestore)(selection)
        // Drop them from the grid immediately (page/offset-agnostic), then reconcile via refetch.
        if (toTrash) removePicturesFromLists(queryClient, picture_ids)
        invalidatePicturesAndTags(queryClient)
        void queryClient.invalidateQueries({queryKey: ['hierarchies']})
        invalidateStorageDebounced(queryClient)
        return picture_ids
    }
    const run = (toTrash: boolean) => async (selection: PictureSelection) => {
        const ids = await send(toTrash, selection)
        const where = toTrash ? 'in the trash' : 'out of the trash'
        if (!ids.length) return notify(`Already ${where}`)
        const flip = async (to: boolean) => {
            const changed = await send(to, {include_ids: ids})
            if (!changed.length) throw new Error('These photos have changed since.')
        }
        notify(`${photoCount(ids.length)} ${toTrash ? 'moved to trash' : 'restored'}`, {
            undo: () => flip(!toTrash),
            redo: () => flip(toTrash),
        })
    }

    const trash = useMutation({
        mutationFn: run(true),
        onError: (error: unknown) => toast.error('Could not move to trash', {description: apiErrorMessage(error)}),
    })
    const restore = useMutation({
        mutationFn: run(false),
        onError: (error: unknown) => toast.error('Could not restore', {description: apiErrorMessage(error)}),
    })
    return {trash, restore}
}

/**
 * Copy ("rescue") a picture into the caller's library as a new owned picture (feature 11). The new
 * picture and its pipeline tags land asynchronously, so we invalidate pictures + tags immediately
 * and again shortly after (mirroring the upload flow).
 */
export function useCopyPicture() {
    const queryClient = useQueryClient()
    return useMutation({
        mutationFn: copyPicture,
        onSuccess: () => {
            invalidatePicturesAndTags(queryClient)
            setTimeout(() => invalidatePicturesAndTags(queryClient), 1500)
            notify('Copied to your library; its thumbnail appears once processed')
        },
        onError: (error: unknown) => toast.error('Could not copy', {description: apiErrorMessage(error)}),
    })
}
