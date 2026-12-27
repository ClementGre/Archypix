// User-facing names of internal concepts (feature 41 §4); code, API and docs keep the internal ones.
// Per-kind labels live beside their colours: `SOURCE_LABEL`, `KIND_LABEL`, `SERVICE_TYPE_LABEL`, `MODEL_KIND_LABEL`.
export const TERMS = {
    automations: 'Automations',
    newAutomation: 'New automation',
    sharedAlbumFiling: 'Shared-album filing',
    smartGroups: 'Smart groups',
    newSmartGroup: 'New smart group',
    unnamedSmartGroup: 'Unnamed smart group',
    hierarchies: 'Folder hierarchies',
    hierarchy: 'Folder hierarchy',
    sharedWithMe: 'Shared with me',
    sharedByMe: 'Shared by me',
    mainView: 'Main view',
    appliesTo: 'Applies to',
    onlyWhenTagged: 'Only when tagged',
    notWhenTagged: 'Not when tagged',
    editable: 'Editable',
    possiblyIncomplete: 'Possibly incomplete',
    updatingTags: 'Updating tags',
    savingMetadata: 'Saving details to files',
    creatingThumbnails: 'Creating thumbnails',
    analyzingPhotos: 'Analyzing photos',
} as const
