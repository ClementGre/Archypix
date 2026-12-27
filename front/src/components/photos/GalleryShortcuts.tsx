import {useMemo, useState} from 'react'
import {useSearchParams} from 'react-router-dom'
import {BatchTrashDialog} from '@/components/photos/batch/BatchTrashDialog'
import {useDownload} from '@/hooks/useDownload'
import {useGridShortcuts} from '@/hooks/useGridShortcuts'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {useTrashMutations} from '@/hooks/usePictureEdit'
import {useShortcuts} from '@/hooks/useShortcuts'
import {useFixReference} from '@/stores/fixReference'
import {useGridItems} from '@/stores/gridItems'
import {hasSelection, isSingleSelection, type SelectionScope, toApiSelection, useSelectionStore} from '@/stores/selection'
import {useUIStore} from '@/stores/ui'

/** The gallery's shortcuts on its selection. */
export function GalleryShortcuts({scope}: { scope: SelectionScope }) {
    const query = useSelectionStore((s) => s.query)
    const includeIds = useSelectionStore((s) => s.includeIds)
    const excludeIds = useSelectionStore((s) => s.excludeIds)
    const single = useSelectionStore((s) => (isSingleSelection(s) ? s.includeIds[0] : null))
    const picking = useFixReference((s) => s.active)
    const any = useSelectionStore(hasSelection) && !picking
    const [, setSp] = useSearchParams()
    const {trash} = useTrashMutations()
    const {download} = useDownload()
    const startTagging = useUIStore((s) => s.startTagging)
    const isMobile = useIsMobile()
    const [confirmOpen, setConfirmOpen] = useState(false)
    const selection = useMemo(() => toApiSelection({query, includeIds, excludeIds}), [query, includeIds, excludeIds])
    const itemOf = (id: string) => useGridItems.getState().items.find((i) => i.id === id)

    useGridShortcuts(scope)
    useShortcuts({
        openPicture: !!single && (() => setSp((prev) => {
            const next = new URLSearchParams(prev)
            next.set('view', single)
            return next
        })),
        tagSelection: any && (() => startTagging(isMobile)),
        downloadSelected: !!single && (() => void download(single, itemOf(single)?.filename ?? null)),
        // One photo goes straight to the trash: a deliberate shortcut needs no confirmation.
        trashSelection: any && (() => {
            if (!single) return setConfirmOpen(true)
            if (itemOf(single)?.deleted_at) return false
            trash.mutate(single)
        }),
    })

    return <BatchTrashDialog selection={selection} open={confirmOpen} onOpenChange={setConfirmOpen}/>
}
