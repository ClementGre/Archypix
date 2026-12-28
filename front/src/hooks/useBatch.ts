import {useMutation, useQueryClient} from '@tanstack/react-query'
import {toast} from 'sonner'
import {type BatchCreatorBody, batchEditExif, type BatchExifBody, batchSetCreator} from '@/api/pictures'
import {apiErrorMessage} from '@/api/client'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import {photoCount} from '@/lib/utils'
import {notify} from '@/stores/history'

/**
 * Batch metadata writes over a selection (feature 14 §6). Each invalidates the picture/tag/browse
 * caches on success — which also refreshes the `/aggregate` panel (its key is under `['pictures']`).
 * Confirmation + dry-run are handled by {@link BatchConfirmDialog}; these are the apply calls.
 */
export function useBatchMutations() {
    const qc = useQueryClient()
    const invalidate = () => {
        invalidatePicturesAndTags(qc)
        void qc.invalidateQueries({queryKey: ['hierarchies']})
    }
    const onError = (label: string) => (e: unknown) => toast.error(label, {description: apiErrorMessage(e)})

    const exif = useMutation({
        mutationFn: (body: BatchExifBody) => batchEditExif(body),
        onSuccess: invalidate,
        onError: onError('Could not edit EXIF'),
    })
    const creator = useMutation({
        mutationFn: (body: BatchCreatorBody) => batchSetCreator(body),
        onSuccess: ({affected}) => {
            invalidate()
            notify(`Creator changed on ${photoCount(affected)}`)
        },
        onError: onError('Could not set creator'),
    })

    return {exif, creator}
}
