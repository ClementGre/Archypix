// The details panel's Faces section (feature 40 §16): who is on the picture with their face crops,
// the face-unknown people, how many faces nobody is on, and *Edit faces* (the Lightbox faces mode).

import {useNavigate, useSearchParams} from 'react-router-dom'
import {ScanFace} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Section} from '@/components/photos/detail/Section'
import {OrientedCoverImage} from '@/components/photos/CoverThumb'
import {usePeopleGroups, usePictureFaces} from '@/hooks/useGrouping'
import {useLightboxStore} from '@/stores/lightbox'
import {isUnknownFace, personName, personNames} from '@/lib/faces'
import {cn} from '@/lib/utils'
import {FACES_OUT_OF_SCOPE} from '@/lib/models'

export function FacesSection({pictureId}: { pictureId: string }) {
    const navigate = useNavigate()
    const [, setSp] = useSearchParams()
    const setFacesMode = useLightboxStore((s) => s.setFacesMode)
    const {data: faces} = usePictureFaces(pictureId)
    const {model, groups} = usePeopleGroups()
    if (!faces) return null
    const names = personNames(groups)
    const placed = faces.faces.filter((f) => f.person)
    const unknown = faces.faces.filter(isUnknownFace).length
    const editFaces = () => {
        setFacesMode(true)
        setSp((prev) => {
            const next = new URLSearchParams(prev)
            next.set('view', pictureId)
            return next
        })
    }
    const openPerson = (id: string) => model && navigate(`/models/${model.id}?group=${id}`)

    return (
        <Section
            id="faces"
            title="Faces"
            count={placed.length + faces.face_unknown.length}
        >
            {!faces.analysed ? (
                <p className="text-xs text-muted-foreground">Not processed yet.</p>
            ) : (
                <div className="space-y-2">
                    {faces.faces.length === 0 && faces.face_unknown.length === 0 && (
                        <p className="text-xs text-muted-foreground">No faces found.</p>
                    )}
                    {placed.length > 0 && (
                        <div className="flex flex-wrap gap-2">
                            {placed.map((f) => (
                                <button key={f.id} onClick={() => openPerson(f.person!.person_id)}
                                        className="flex w-14 flex-col items-center gap-0.5 text-[11px] hover:text-primary">
                                    <OrientedCoverImage pictureId={pictureId} focus={f.bbox} className="h-12 w-12 rounded-full bg-muted"/>
                                    <span className={cn('w-full truncate text-center', f.person!.how === 'auto' && 'italic text-muted-foreground')}>
                                        {personName(names, f.person!)}
                                    </span>
                                </button>
                            ))}
                        </div>
                    )}
                    {faces.face_unknown.length > 0 && (
                        <div className="flex flex-wrap items-center gap-1">
                            {faces.face_unknown.map((p) => (
                                <button key={p.person_id} onClick={() => openPerson(p.person_id)}
                                        className="rounded-full border border-dashed px-2 py-0.5 text-xs hover:border-primary/60"
                                        title="Tagged, but on no face of this picture">
                                    {personName(names, p)}
                                </button>
                            ))}
                            <span className="text-[11px] text-muted-foreground">face unknown</span>
                        </div>
                    )}
                    {(unknown > 0 || !faces.in_scope) && (
                        <p className="text-xs text-muted-foreground">
                            {!faces.in_scope ? `${FACES_OUT_OF_SCOPE}.` : `${unknown} face${unknown === 1 ? '' : 's'} nobody is on.`}
                        </p>
                    )}
                    {/* Also with no face detected: one can be drawn (§10.5). */}
                    <Button variant="outline" size="sm" className="h-7 w-full gap-1.5 text-xs" onClick={editFaces}>
                        <ScanFace className="h-3.5 w-3.5"/> Edit faces
                    </Button>
                </div>
            )}
        </Section>
    )
}
