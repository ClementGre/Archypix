// The status messages of the session and what can be undone among them (feature 47).

import {toast} from 'sonner'
import {create} from 'zustand'
import {apiErrorMessage} from '@/api/client'
import {useAuthStore} from '@/stores/auth'

export interface Step {
    undo: () => Promise<unknown>
    redo: () => Promise<unknown>
}

export interface Entry {
    id: number
    text: string
    at: number
    /** Absent when there is nothing to undo, or no more. */
    step?: Step
    undone: boolean
}

interface HistoryState {
    /** Newest first. */
    entries: Entry[]
    /** The entry the bottom bar is showing. */
    shownId: number | null
    /** The history menu. */
    open: boolean
    setOpen: (open: boolean) => void
}

const MAX_ENTRIES = 30
const SHOW_MS = 6000

export const useHistoryStore = create<HistoryState>((set) => ({
    entries: [],
    shownId: null,
    open: false,
    setOpen: (open) => set({open}),
}))

const {getState: get, setState: set} = useHistoryStore

let nextId = 1
/** Steps queued before a logout must not run after it. */
let session = 0
let hideTimer: ReturnType<typeof setTimeout> | undefined

useAuthStore.subscribe((now, before) => {
    if (!before.accessToken || now.accessToken) return
    session++
    set({entries: [], shownId: null, open: false})
})

function show(id: number) {
    clearTimeout(hideTimer)
    set({shownId: id})
    hideTimer = setTimeout(() => set({shownId: null}), SHOW_MS)
}

/** Say something in the bottom bar and keep it in the history; with a step, it can be undone. */
export function notify(text: string, step?: Step): void {
    const id = nextId++
    // A new action makes the undone ones impossible to redo.
    const past = step ? get().entries.map((e) => (e.undone ? {...e, step: undefined} : e)) : get().entries
    set({entries: [{id, text, at: Date.now(), step, undone: false}, ...past].slice(0, MAX_ENTRIES)})
    show(id)
}

/** The next entry each key acts on: the last one done, the last one undone. */
export const nextUndo = (entries: Entry[]) => entries.find((e) => e.step && !e.undone)
export const nextRedo = (entries: Entry[]) => entries.findLast((e) => e.step && e.undone)

let queue: Promise<unknown> = Promise.resolve()

/** One after the other: each step assumes the previous one is over. */
const enqueue = (run: () => Promise<unknown>) => {
    const mine = session
    queue = queue.then(() => (mine === session ? run() : undefined))
}

async function move(entry: Entry | undefined, undo: boolean): Promise<boolean> {
    if (!entry?.step) return false
    const mine = session
    const patch = (fields: Partial<Entry>) =>
        set({entries: get().entries.map((e) => (e.id === entry.id ? {...e, ...fields} : e))})
    try {
        await (undo ? entry.step.undo() : entry.step.redo())
        if (mine !== session) return false
        patch({undone: undo})
        show(entry.id)
        return true
    } catch (e) {
        if (mine !== session) return false
        patch({step: undefined})
        toast.error(`Could not ${undo ? 'undo' : 'redo'}: ${entry.text}`, {description: apiErrorMessage(e)})
        return false
    }
}

export const undoLast = () => enqueue(() => move(nextUndo(get().entries), true))
export const redoLast = () => enqueue(() => move(nextRedo(get().entries), false))

/** Undo everything back to this entry or, when it is undone, redo everything up to it. */
export const travelTo = (id: number) => enqueue(async () => {
    const target = get().entries.find((e) => e.id === id)
    if (!target?.step) return
    const undo = !target.undone
    for (; ;) {
        const next = undo ? nextUndo(get().entries) : nextRedo(get().entries)
        if (!next || !(await move(next, undo)) || next.id === id) return
    }
})
