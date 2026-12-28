import {useEffect, useState} from 'react'
import {
    AlertDialog,
    AlertDialogAction,
    AlertDialogCancel,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import {Button} from '@/components/ui/button'
import {batchEditTags} from '@/api/tags'
import {useEditTags} from '@/hooks/useTags'
import {areSiblings} from '@/stores/tagDrag'
import type {BatchDryRun, PictureSelection} from '@/lib/types'

export interface TagDrop {
    selection: PictureSelection
    count: number
    sourceTag: string | null
    targetTag: string
    /** Display name of the target, for the wording. */
    targetName: string
    /** Display name of the source, when there is one. */
    sourceName: string | null
}

/**
 * The drop confirmation (feature 34 §9), for a select-all or a drop on a sibling tag (`useTagDrop`),
 * with real figures from `batchEditTags({dry_run: true})` rather than a raw count.
 */
export function TagDropDialog({drop, onClose}: { drop: TagDrop | null; onClose: () => void }) {
    const edit = useEditTags()
    const [dry, setDry] = useState<BatchDryRun | null>(null)

    useEffect(() => {
        setDry(null)
        if (!drop) return
        let live = true
        void batchEditTags({selection: drop.selection, add_tags: [drop.targetTag], dry_run: true})
            .then((d) => live && setDry(d))
            .catch(() => undefined)
        return () => {
            live = false
        }
    }, [drop])

    if (!drop) return null
    const sibling = !!drop.sourceTag && areSiblings(drop.sourceTag, drop.targetTag)

    const apply = (alsoRemoveSource: boolean) => {
        const remove = alsoRemoveSource && drop.sourceTag ? [drop.sourceTag] : []
        edit.mutate({selection: drop.selection, add_tags: [drop.targetTag], remove_tags: remove})
        onClose()
    }

    // `count` is 0 for a select-all over a query — the dry run is the authority either way (§9).
    const total = dry?.affected ?? drop.count
    const added = dry?.added ?? total

    return (
        <AlertDialog open onOpenChange={(o) => !o && onClose()}>
            <AlertDialogContent>
                <AlertDialogHeader>
                    <AlertDialogTitle>
                        Add {total} photo{total === 1 ? '' : 's'} to {drop.targetName}?
                    </AlertDialogTitle>
                    <AlertDialogDescription>
                        {dry
                            ? `${added} will gain the tag${added < total ? `; ${total - added} already have it` : ''}.`
                            : 'Checking…'}
                        {sibling && drop.sourceName && ` They are currently in ${drop.sourceName}.`}
                    </AlertDialogDescription>
                </AlertDialogHeader>
                <AlertDialogFooter>
                    <AlertDialogCancel>Cancel</AlertDialogCancel>
                    {sibling && drop.sourceName ? (
                        <>
                            <Button variant="outline" onClick={() => apply(false)}>Add only</Button>
                            <AlertDialogAction onClick={() => apply(true)}>
                                Add and remove {drop.sourceName}
                            </AlertDialogAction>
                        </>
                    ) : (
                        <AlertDialogAction onClick={() => apply(false)}>Add</AlertDialogAction>
                    )}
                </AlertDialogFooter>
            </AlertDialogContent>
        </AlertDialog>
    )
}
