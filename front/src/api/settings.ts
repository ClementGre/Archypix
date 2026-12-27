import {apiClient} from '@/api/client'
import type {
    Activity,
    Hemisphere,
    SensitiveDisplayMode,
    StarterPiece,
    StarterPieceState,
    StorageInfo,
    UserProfile,
    UserSettings,
    VersioningMode,
} from '@/lib/types'

export async function getSettings(): Promise<UserSettings> {
    const {data} = await apiClient.get<UserSettings>('/api/authenticated/settings')
    return data
}

/** The caller's storage quota, usage, and breakdown (feature 22). */
export async function getStorage(): Promise<StorageInfo> {
    const {data} = await apiClient.get<StorageInfo>('/api/authenticated/me/storage')
    return data
}

/** The caller's background work still waiting. */
export async function getActivity(): Promise<Activity> {
    const {data} = await apiClient.get<Activity>('/api/authenticated/activity')
    return data
}

export async function updateSettings(body: {
    versioning_mode?: VersioningMode
    trash_retention_days?: number
    hemisphere?: Hemisphere
    sensitive_display_mode?: SensitiveDisplayMode
    faces_enabled?: boolean
    onboarded?: boolean
    advanced_ui?: boolean
}): Promise<UserSettings> {
    const {data} = await apiClient.patch<UserSettings>('/api/authenticated/settings', body)
    return data
}

export async function updateProfile(body: { display_name?: string; email?: string }): Promise<UserProfile> {
    const {data} = await apiClient.patch<UserProfile>('/api/authenticated/users/me', body)
    return data
}

/** The starter pieces (feature 41 §2): present, and addable. */
export async function getStarter(): Promise<StarterPieceState[]> {
    const {data} = await apiClient.get<StarterPieceState[]>('/api/authenticated/me/starter')
    return data
}

export async function editStarter(body: { add?: StarterPiece[]; remove?: StarterPiece[] }): Promise<StarterPieceState[]> {
    const {data} = await apiClient.post<StarterPieceState[]>('/api/authenticated/me/starter', body)
    return data
}
