import {apiClient} from './client'
import type {
    ConceptDefaults,
    FaceChoice,
    GroupingModel,
    MlStatusCounts,
    ModelGroup,
    ModelKind,
    ModelSuggestion,
    PeopleSettings,
    PictureFaces,
    PictureListResponse,
    PictureVariant,
    TimelineSettings,
} from '@/lib/types'

const BASE = '/api/authenticated/grouping-models'

/** The one people model, created on first use; `409` while the user's faces are off. */
export async function getPeopleModel(): Promise<GroupingModel> {
    const {data} = await apiClient.get<GroupingModel>(`${BASE}/people`)
    return data
}

/** `thresholds`: the instance's concept / probe defaults in force. */
export async function listModels(): Promise<{
    models: GroupingModel[]
    starter_concepts: string[]
    thresholds: ConceptDefaults
}> {
    const {data} = await apiClient.get(BASE)
    return data
}

export async function getModel(id: string): Promise<GroupingModel> {
    const {data} = await apiClient.get<GroupingModel>(`${BASE}/${id}`)
    return data
}

export async function createModel(body: {
    kind: ModelKind
    name?: string
    requires?: string[]
    excludes?: string[]
}): Promise<GroupingModel> {
    const {data} = await apiClient.post<GroupingModel>(BASE, body)
    return data
}

export interface ModelPatch {
    name?: string
    requires?: string[]
    excludes?: string[]
    settings?: PeopleSettings | TimelineSettings
}

export async function updateModel(id: string, body: ModelPatch): Promise<GroupingModel> {
    const {data} = await apiClient.patch<GroupingModel>(`${BASE}/${id}`, body)
    return data
}

export async function deleteModel(id: string, promoteTags: boolean): Promise<void> {
    await apiClient.delete(`${BASE}/${id}`, {params: {promote_tags: promoteTags}})
}

export async function listGroups(modelId: string): Promise<ModelGroup[]> {
    const {data} = await apiClient.get<ModelGroup[]>(`${BASE}/${modelId}/groups`)
    return data
}

export interface NewGroupBody {
    slug: string
    parent_id?: string | null
    prompts?: string[]
    threshold?: number
    exclusive?: boolean
}

export async function createGroup(modelId: string, body: NewGroupBody): Promise<ModelGroup> {
    const {data} = await apiClient.post<ModelGroup>(`${BASE}/${modelId}/groups`, body)
    return data
}

/** Timeline board corrections (§7.3): the first three append the group's place to a settings list. */
export type PlaceCorrection = 'zone' | 'not_zone' | 'split_series' | 'detach' | 'reattach'

/** `threshold: null` resets it to the active scorer's default; people: `category` / `identity` null
 *  reset to the default category / unlink. */
export interface GroupPatch {
    correction?: PlaceCorrection
    slug?: string
    /** A free name: the server derives the label and keeps the name as the display name. */
    name?: string
    hidden?: boolean
    prompts?: string[]
    threshold?: number | null
    exclusive?: boolean
    category?: string | null
    identity?: string | null
    share_name?: boolean
}

export async function updateGroup(modelId: string, groupId: string, body: GroupPatch): Promise<void> {
    await apiClient.patch(`${BASE}/${modelId}/groups/${groupId}`, body)
}

export async function mergeGroup(modelId: string, groupId: string, into: string): Promise<void> {
    await apiClient.post(`${BASE}/${modelId}/groups/${groupId}/merge`, {into})
}

export async function deleteGroup(modelId: string, groupId: string): Promise<void> {
    await apiClient.delete(`${BASE}/${modelId}/groups/${groupId}`)
}

export async function listSuggestions(modelId: string): Promise<ModelSuggestion[]> {
    const {data} = await apiClient.get<ModelSuggestion[]>(`${BASE}/${modelId}/suggestions`)
    return data
}

export async function dismissSuggestion(modelId: string, key: string): Promise<void> {
    await apiClient.delete(`${BASE}/${modelId}/suggestions/${encodeURIComponent(key)}`)
}

export type ModelPictureState = 'members' | 'unmatched' | 'face_unknown' | 'pool'

export async function listModelPictures(modelId: string, params: {
    group?: string | null
    state: ModelPictureState
    page: number
    page_size: number
    thumbnail: PictureVariant
}): Promise<PictureListResponse> {
    const {group, ...rest} = params
    const {data} = await apiClient.get<PictureListResponse>(`${BASE}/${modelId}/pictures`, {
        params: {...rest, ...(group ? {group} : {})},
    })
    return data
}

export async function getPictureFaces(pictureId: string): Promise<PictureFaces> {
    const {data} = await apiClient.get<PictureFaces>(`/api/authenticated/pictures/${pictureId}/faces`)
    return data
}

/** Returns the re-solved faces. */
export async function editFace(pictureId: string, faceId: string, person: FaceChoice): Promise<PictureFaces> {
    const {data} = await apiClient.put<PictureFaces>(`/api/authenticated/pictures/${pictureId}/faces/${faceId}`, {person})
    return data
}

/** Draw a face the detector missed (`bbox` in the raw frame) on a person. */
export async function drawFace(pictureId: string, bbox: number[], person: string | { new: string }): Promise<PictureFaces> {
    const {data} = await apiClient.post<PictureFaces>(`/api/authenticated/pictures/${pictureId}/faces`, {bbox, person})
    return data
}

/** Every face nobody is on or pinned to becomes *not a person*. */
export async function flagUnknownFaces(pictureId: string): Promise<PictureFaces> {
    const {data} = await apiClient.post<PictureFaces>(`/api/authenticated/pictures/${pictureId}/faces/not-a-person`)
    return data
}

export async function getMlStatus(): Promise<MlStatusCounts> {
    const {data} = await apiClient.get<MlStatusCounts>('/api/authenticated/ml/status')
    return data
}
