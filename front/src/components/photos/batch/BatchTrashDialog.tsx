import {dryRunTrash} from '@/api/pictures'
import {useTrashMutations} from '@/hooks/usePictureEdit'
import {useSelectionStore} from '@/stores/selection'
import type {PictureSelection} from '@/lib/types'
import {BatchConfirmDialog} from './BatchConfirmDialog'

export type TrashAction = 'trash' | 'restore'

const WORDING = {
    trash: {
        title: 'Move selection to trash?',
        description: 'Owned photos are purged after your retention window; received photos are only hidden locally.',
        confirmLabel: 'Move to trash',
        destructive: true,
    },
    restore: {
        title: 'Restore selection?',
        description: 'Takes every selected photo that is in the trash out of it.',
        confirmLabel: 'Restore',
        destructive: false,
    },
}

/** The confirmation of a trash or a restore of everything selected; picked photos need none (feature 47 §6). */
export function BatchTrashDialog({selection, action, onClose}: {
    selection: PictureSelection
    action: TrashAction | null
    onClose: () => void
}) {
    const clear = useSelectionStore((s) => s.clear)
    const mutations = useTrashMutations()
    if (!action) return null

    return (
        <BatchConfirmDialog
            open
            onOpenChange={(o) => !o && onClose()}
            {...WORDING[action]}
            dryRun={() => dryRunTrash(action, selection)}
            onConfirm={() => mutations[action].mutateAsync(selection).then(clear, () => undefined)}
        />
    )
}
