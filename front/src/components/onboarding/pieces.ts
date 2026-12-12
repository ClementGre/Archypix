// Labels of the starter pack's pieces (feature 41 §2).
import {CalendarDays, FileText, FolderSync, Plane, ScanFace, Smile, Video} from 'lucide-react'
import {TERMS} from '@/lib/terms'
import type {StarterPiece} from '@/lib/types'

export const PIECES: Record<StarterPiece, { label: string; about: string; icon: typeof Plane }> = {
    years: {label: 'Years', icon: CalendarDays, about: 'Every photo tagged with its year, from its date.'},
    timeline: {label: 'Trips and places', icon: Plane, about: 'Trips away from home and the places you keep returning to, from dates and GPS.'},
    people: {label: 'People', icon: ScanFace, about: 'Faces grouped by person. Name one and it learns.'},
    kinds: {label: 'Kinds', icon: FileText, about: 'Screenshots, documents, receipts and more, recognised from the picture.'},
    videos: {label: 'Videos', icon: Video, about: `A rule tagging videos, off until you turn it on in ${TERMS.automations}.`},
    portraits: {label: 'Portraits', icon: Smile, about: `A rule tagging single-face photos, off until you turn it on in ${TERMS.automations}.`},
    library: {label: 'Library folders', icon: FolderSync, about: 'Folders to sync with your phone or computer over WebDAV, each photo once.'},
}
