import {useState} from 'react'
import {useMutation, useQueryClient} from '@tanstack/react-query'
import {toast} from 'sonner'
import {
    copyPicture,
    editPicture,
    editReceivedExif,
    getJob,
    reextractExif,
    resyncExif,
    restorePicture,
    revertExifToFile,
    setCreator,
    trashPicture,
} from '@/api/pictures'
import {apiErrorMessage, errorStatus} from '@/api/client'
import {invalidatePictures, invalidatePicturesAndTags, invalidateStorageDebounced, invalidateTags, removePicturesFromLists,} from '@/lib/invalidation'
import {queryKeys} from '@/lib/constants'
import type {CreatorEditMode, EditPictureResponse, ExifEditMode, ExifField, ExifOverrides, PictureDetail, SetCreatorResponse} from '@/lib/types'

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

export function useEditExif(pictureId: string) {
    const queryClient = useQueryClient()
    const [syncing, setSyncing] = useState(false)

    const mutation = useMutation({
        mutationFn: (body: { set?: Partial<ExifOverrides>; clear?: ExifField[] }) =>
            editPicture(pictureId, body),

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

/** Body of a received-picture EXIF edit: a `set`/`empty`/`clear` delta plus the edit mode. */
type ReceivedExifBody = { mode?: ExifEditMode; set?: Partial<ExifOverrides>; empty?: ExifField[]; clear?: ExifField[] }

/**
 * EXIF edit for a **received** picture (feature 10). Supports both modes of
 * `POST /pictures/{id}/exif`:
 *
 * - `local` — a recipient-local override (DB-only, no file reconcile / job poll), returns `200`.
 * - `propose` — propose to the owner; lands asynchronously, returns `202`. On a `202` we surface a
 *   "sent to owner" toast since the authoritative value only arrives later via re-announce.
 *
 * Mirrors {@link useEditExif}'s `{mutation, syncing}` interface (`syncing` always false) so
 * {@link useExifDraft} can treat owned edits and received edits uniformly.
 */
export function useOverrideExif(pictureId: string) {
    const queryClient = useQueryClient()

    const mutation = useMutation({
        mutationFn: (body: ReceivedExifBody) => editReceivedExif(pictureId, body),
        onSuccess: (res) => {
            // A local override changes captured_at/GPS/… which can re-fire pipeline on the recipient's pictures
            invalidatePicturesAndTags(queryClient)
            // 202 Accepted: the proposal was accepted but the owner applies + re-announces
            // asynchronously, so the authoritative value lands a moment later.
            if (res.status === 202) {
                toast.success('Suggested to owner', {
                    description: 'The owner will apply it and it will sync back to everyone shortly.',
                })
            }
        },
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
export function useSetCreator(pictureId: string) {
    const queryClient = useQueryClient()
    return useMutation({
        mutationFn: (body: { value: string | null; mode?: CreatorEditMode }) => setCreator(pictureId, body),
        onSuccess: (res: SetCreatorResponse) => {
            queryClient.setQueryData<PictureDetail>(queryKeys.picture(pictureId), (old) =>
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
        },
        onError: (error: unknown) => toast.error('Could not update creator', {description: apiErrorMessage(error)}),
    })
}

/** Soft-delete / restore mutations for pictures the user holds. */
export function useTrashMutations() {
    const queryClient = useQueryClient()
    const invalidate = () => {
        invalidatePictures(queryClient)
        invalidateTags(queryClient)
    }

    const trash = useMutation({
        mutationFn: trashPicture,
        onSuccess: (_res, id) => {
            // Drop it from the grid immediately (page/offset-agnostic), then reconcile via refetch.
            removePicturesFromLists(queryClient, [id])
            invalidate()
            invalidateStorageDebounced(queryClient)
        },
        onError: (error: unknown) => toast.error('Could not move to trash', {description: apiErrorMessage(error)}),
    })

    const restore = useMutation({
        mutationFn: restorePicture,
        onSuccess: () => {
            invalidate()
            invalidateStorageDebounced(queryClient)
        },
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
            toast.success('Copied to your library', {
                description: 'A thumbnail will appear once processing finishes.',
            })
        },
        onError: (error: unknown) => toast.error('Could not copy', {description: apiErrorMessage(error)}),
    })
}
