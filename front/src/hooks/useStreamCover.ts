import {toast} from 'sonner'
import {usePictureTags, useTagTree, useWriteTagMeta} from '@/hooks/useTags'
import {useTimelineView} from '@/hooks/useTimelineView'
import {display} from '@/lib/tagTree'
import {streamTagFor} from '@/lib/timeline'
import type {PictureDetail} from '@/lib/types'

/** Making the picture the thumbnail of the tag whose stream shows it; null when none does, or for a
 *  received picture (`cover_picture_id` is validated against the caller). */
export function useStreamCover(picture: PictureDetail): { name: string; set: () => void } | null {
    const {metaByPath, names} = useTagTree()
    const write = useWriteTagMeta()
    const view = useTimelineView()
    const {data: tags} = usePictureTags(picture.id)
    const tag = picture.owner_username == null && tags ? streamTagFor(tags, view.root, view.mode, metaByPath) : null
    if (!tag) return null
    const name = display(tag, names)
    return {
        name,
        set: () => {
            write({tag_path: tag, cover_picture_id: picture.id})
            toast.success(`Thumbnail set for ${name}`)
        },
    }
}
