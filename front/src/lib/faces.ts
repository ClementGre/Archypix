// Faces (feature 40 §10.5): boxes come normalised in the raw-pixel frame; the viewer shows the
// picture oriented, so a box is mapped through the same EXIF orientation as the image.

import type {FaceView, ModelGroup, PictureFaces} from '@/lib/types'
import {groupName} from '@/lib/models'

type Pt = [number, number]

// The raw → display map of a normalised point, matching `orientationTransform` (flip, then rotate cw).
const ORIENT: Record<number, (p: Pt) => Pt> = {
    1: ([u, v]) => [u, v],
    2: ([u, v]) => [1 - u, v],
    3: ([u, v]) => [1 - u, 1 - v],
    4: ([u, v]) => [u, 1 - v],
    5: ([u, v]) => [v, u],
    6: ([u, v]) => [1 - v, u],
    7: ([u, v]) => [1 - v, 1 - u],
    8: ([u, v]) => [v, 1 - u],
}

/** A raw-frame `[x, y, w, h]` box in the displayed (oriented) frame, still normalised. */
export function orientBox(bbox: number[], orientation?: number | null): [number, number, number, number] {
    const f = ORIENT[orientation ?? 1] ?? ORIENT[1]
    const [x, y, w, h] = bbox
    const [a, b] = [f([x, y]), f([x + w, y + h])]
    return [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1])]
}

/** A displayed (oriented) box back in the raw frame: each orientation is its own inverse but 6 / 8. */
export const unorientBox = (box: number[], orientation?: number | null) =>
    orientBox(box, orientation === 6 ? 8 : orientation === 8 ? 6 : orientation)

/** A face nobody is placed on that could still be someone (the pool, plus held faces). */
export const isUnknownFace = (f: FaceView) => !f.person && f.eligible && !f.not_a_person

/** The person to offer for a face nobody is on or decided about, when one is likely. */
export function likelyPerson(f: FaceView, groups: ModelGroup[]): ModelGroup | null {
    const best = f.suggestions?.[0]
    if (!best?.likely || !isUnknownFace(f) || f.pin) return null
    return groups.find((g) => g.id === best.person_id) ?? null
}

/** What *the rest are not people* flags: detected faces nobody is on or pinned to, unflagged. */
export const isRestFace = (f: FaceView) => !f.drawn && !f.person && !f.pin && !f.not_a_person

/** Display names of the people model's groups, by id. */
export function personNames(groups: ModelGroup[]): Map<string, string> {
    return new Map(groups.map((g) => [g.id, groupName(g)]))
}

export const personName = (names: Map<string, string>, ref: { person_id: string; slug: string }) =>
    names.get(ref.person_id) ?? ref.slug

/** Faces worth drawing: placed, pinned or flagged ones, plus eligible ones. */
export const shownFaces = (faces: PictureFaces) =>
    faces.faces.filter((f) => f.eligible || f.person || f.pin || f.not_a_person)

/** Minimum face sizes offered (√ of the box's share of the picture). Estimates to tune — doc/features/44 §2.1. */
export const FACE_SIZE_PRESETS = [
    {label: 'No background people', min: 0.07},
    {label: 'Clearly visible', min: 0.12},
    {label: 'Close-ups only', min: 0.25},
]

/** About the smallest face placed automatically (44 §2). */
export const FACE_SIZE_FLOOR = 0.04

export const faceSizeLabel = (min: number) => `${Number((min * 100).toFixed(1))}%`
