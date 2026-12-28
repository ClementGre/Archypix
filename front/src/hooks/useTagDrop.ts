import {useCallback, useState} from 'react'
import type {TagDrop} from '@/components/tags/TagDropDialog'
import {useEditTags, useTagNames} from '@/hooks/useTags'
import {display, type TagNode} from '@/lib/tagTree'
import {areSiblings, useTagDragStore} from '@/stores/tagDrag'

/** Dropping the dragged photos on a tag (feature 34 §9): applied at once, unless `TagDropDialog` has something to ask. */
export function useTagDrop() {
    const drag = useTagDragStore()
    const names = useTagNames()
    const {mutate: edit} = useEditTags()
    const [drop, setDrop] = useState<TagDrop | null>(null)

    const onDrop = useCallback((target: TagNode) => {
        const {selection, count, sourceTag} = drag
        if (!selection) return
        drag.end()
        const sibling = !!sourceTag && areSiblings(sourceTag, target.path)
        if (!selection.query && !sibling) return edit({selection, add_tags: [target.path]})
        setDrop({
            selection, count, sourceTag,
            targetTag: target.path,
            targetName: target.name,
            sourceName: sourceTag ? display(sourceTag, names) : null,
        })
    }, [drag, edit, names])

    return {drop, closeDrop: () => setDrop(null), onDrop}
}
