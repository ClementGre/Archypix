// Every keyboard shortcut of the app: `useShortcuts` binds them by id, `ShortcutsDialog` lists them.

/** `gallery` ones rest while the viewer is open. */
type Scope = 'app' | 'gallery' | 'viewer'

export interface Shortcut {
    scope: Scope
    label: string
    /** Alternatives, matched on `event.key` (so on the letter, whatever the layout): `mod+a` (⌘ or Ctrl), `shift+f`, `g p` (one then the other). */
    keys: string[]
    /** Also while a field has the focus. */
    typing?: boolean
    /** Holding the key repeats it. */
    repeat?: boolean
    /** Every binding runs, not only the last one mounted. */
    every?: boolean
}

const TRASH_KEYS = ['Delete', 'mod+Backspace']

const define = <K extends string>(shortcuts: Record<K, Shortcut>) => shortcuts

export const SHORTCUTS = define({
    help: {scope: 'app', label: 'Show the keyboard shortcuts', keys: ['?']},
    undo: {scope: 'app', label: 'Undo', keys: ['mod+z']},
    redo: {scope: 'app', label: 'Redo', keys: ['mod+shift+z', 'mod+y']},
    history: {scope: 'app', label: 'Show or hide the history', keys: ['h']},
    save: {scope: 'app', label: 'Save the open editor', keys: ['mod+s'], typing: true, every: true},
    goGallery: {scope: 'app', label: 'Go to the gallery', keys: ['g p']},
    goTags: {scope: 'app', label: 'Go to the tags', keys: ['g t']},
    goSharedWithMe: {scope: 'app', label: 'Go to Shared with me', keys: ['g s']},
    goSharedByMe: {scope: 'app', label: 'Go to Shared by me', keys: ['g b']},
    goHierarchies: {scope: 'app', label: 'Go to the folder hierarchies', keys: ['g h']},
    goAutomations: {scope: 'app', label: 'Go to the automations', keys: ['g a']},
    goSmartGroups: {scope: 'app', label: 'Go to the smart groups', keys: ['g m']},
    goSettings: {scope: 'app', label: 'Go to the settings', keys: ['g ,']},

    search: {scope: 'gallery', label: 'Search', keys: ['/']},
    selectAll: {scope: 'gallery', label: 'Select all', keys: ['mod+a']},
    invertSelection: {scope: 'gallery', label: 'Invert the selection', keys: ['shift+i']},
    clearSelection: {scope: 'gallery', label: 'Clear the selection', keys: ['Escape']},
    openPicture: {scope: 'gallery', label: 'Open the selected photo', keys: ['o']},
    tagSelection: {scope: 'gallery', label: 'Add a tag to the selection', keys: ['t']},
    downloadSelected: {scope: 'gallery', label: 'Download the selected photo', keys: ['d']},
    trashSelection: {scope: 'gallery', label: 'Move the selection to the trash', keys: TRASH_KEYS},
    leftPanel: {scope: 'gallery', label: 'Show or hide the left panel', keys: ['b']},
    detailsPanel: {scope: 'gallery', label: 'Show or hide the details panel', keys: ['i']},
    movePhoto: {
        scope: 'gallery', label: 'Select the next photo in that direction', repeat: true,
        keys: ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'],
    },
    extendSelection: {
        scope: 'gallery', label: 'Extend the selection', repeat: true,
        keys: ['shift+ArrowLeft', 'shift+ArrowRight', 'shift+ArrowUp', 'shift+ArrowDown'],
    },
    larger: {scope: 'gallery', label: 'Larger thumbnails', keys: ['+', '='], repeat: true},
    smaller: {scope: 'gallery', label: 'Smaller thumbnails', keys: ['-'], repeat: true},
    upload: {scope: 'gallery', label: 'Upload photos', keys: ['u']},
    refresh: {scope: 'gallery', label: 'Refresh', keys: ['r']},

    previous: {scope: 'viewer', label: 'Previous photo', keys: ['ArrowLeft'], repeat: true},
    next: {scope: 'viewer', label: 'Next photo', keys: ['ArrowRight'], repeat: true},
    closeViewer: {scope: 'viewer', label: 'Close the viewer', keys: ['Escape']},
    zoomIn: {scope: 'viewer', label: 'Zoom in', keys: ['+', '='], repeat: true},
    zoomOut: {scope: 'viewer', label: 'Zoom out', keys: ['-'], repeat: true},
    zoomReset: {scope: 'viewer', label: 'Fit to the screen', keys: ['0']},
    fullscreen: {scope: 'viewer', label: 'Full screen', keys: ['shift+f']},
    faces: {scope: 'viewer', label: 'Show or hide faces', keys: ['f']},
    showDetails: {scope: 'viewer', label: 'Close and show the details', keys: ['i']},
    tagPicture: {scope: 'viewer', label: 'Close and add a tag', keys: ['t']},
    setCover: {scope: 'viewer', label: 'Set as thumbnail of the current tag', keys: ['s']},
    rotateRight: {scope: 'viewer', label: 'Rotate right', keys: ['r']},
    rotateLeft: {scope: 'viewer', label: 'Rotate left', keys: ['shift+r']},
    downloadPicture: {scope: 'viewer', label: 'Download the original', keys: ['d']},
    originalQuality: {scope: 'viewer', label: 'Original quality on or off', keys: ['o']},
    topBar: {scope: 'viewer', label: 'Show or hide the top bar', keys: ['b']},
    carousel: {scope: 'viewer', label: 'Show or hide the carousel', keys: ['v']},
    trashPicture: {scope: 'viewer', label: 'Move to the trash', keys: TRASH_KEYS},
})

export type ShortcutId = keyof typeof SHORTCUTS

/** The player's own keys (Vidstack), while a video or a sound is open. ←/→ stay the viewer's: j/l seek. */
export const MEDIA_KEY_SHORTCUTS = {
    togglePaused: 'k Space',
    toggleMuted: 'm',
    toggleFullscreen: 'f',
    togglePictureInPicture: 'i',
    toggleCaptions: 'c',
    seekBackward: 'j J',
    seekForward: 'l L',
    volumeUp: 'ArrowUp',
    volumeDown: 'ArrowDown',
    speedUp: '. >',
    slowDown: ', <',
} as const

const row = (label: string, ...keys: string[]) => ({label, keys})

const scoped = (scope: Scope) => Object.values<Shortcut>(SHORTCUTS).filter((s) => s.scope === scope)

/** The help dialog's content. */
export const SHORTCUT_GROUPS: { title: string; rows: { label: string; keys: string[] }[] }[] = [
    {title: 'Everywhere', rows: scoped('app')},
    {
        title: 'History', rows: [
            row('Previous or next message', 'ArrowUp', 'ArrowDown'), row('First or last message', 'Home', 'End'),
            row('Undo back to it, or redo up to it', 'Enter'),
        ],
    },
    {title: 'Gallery', rows: scoped('gallery')},
    {title: 'Viewer', rows: scoped('viewer')},
    {
        title: 'Video and audio', rows: [
            row('Play or pause', 'k', 'Space'), row('Back / forward', 'j', 'l'), row('Mute', 'm'),
            row('Volume', 'ArrowUp', 'ArrowDown'), row('Full screen', 'f'), row('Picture in picture', 'i'),
            row('Captions', 'c'), row('Slower / faster', ',', '.'),
        ],
    },
]

const IS_MAC = /Mac|iPhone|iPad/.test(navigator.platform)

const KEY_NAMES: Record<string, string> = {
    mod: IS_MAC ? '⌘' : 'Ctrl', shift: IS_MAC ? '⇧' : 'Shift', Backspace: IS_MAC ? '⌫' : 'Backspace', Delete: 'Del',
    Escape: 'Esc', ArrowLeft: '←', ArrowRight: '→', ArrowUp: '↑', ArrowDown: '↓',
}

/** The keys to draw for a combination, e.g. `['⌘', 'A']`. */
export const keyNames = (combo: string): string[] =>
    combo.split(/(?<=.)\+(?=.)| /).map((k) => KEY_NAMES[k] ?? (k.length === 1 ? k.toUpperCase() : k))

/** Whether the event is this one-step combination. */
export function matches(e: KeyboardEvent, combo: string): boolean {
    const parts = combo.split(/(?<=.)\+(?=.)/)
    const key = parts.pop()!
    if (e.altKey || (e.metaKey || e.ctrlKey) !== parts.includes('mod')) return false
    const letter = /^[a-z]$/.test(key)
    // A sign may need Shift on one layout and not on another (`/` and `?` on AZERTY).
    if ((letter || key.length > 1) && e.shiftKey !== parts.includes('shift')) return false
    return (letter ? e.key.toLowerCase() : e.key) === key
}
