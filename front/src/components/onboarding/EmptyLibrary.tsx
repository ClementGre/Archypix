import {ImagePlus} from 'lucide-react'
import {useStorage} from '@/hooks/useSettings'
import {GetPhotosIn} from './GetPhotosIn'

/** The gallery root before the first upload (feature 41 §3.3): the starter tags already show as
 *  empty blocks below, so this says how to fill them. */
export function EmptyLibrary() {
    const {data: storage} = useStorage()
    if (!storage || storage.used_bytes > 0) return null
    return (
        <div className="mb-4 flex flex-col items-center gap-3 rounded-lg border border-dashed p-8 text-center">
            <ImagePlus className="h-8 w-8 text-muted-foreground"/>
            <div>
                <p className="text-sm font-medium">Your library is empty</p>
                <p className="text-sm text-muted-foreground">Add photos and they are sorted into the tags below on their own.</p>
            </div>
            <GetPhotosIn/>
        </div>
    )
}
