import {apiClient} from './client'
import type {
    GroupingModel,
    MlStatusCounts,
    ModelGroup,
    ModelKind,
    PictureListResponse,
    PictureVariant,
} from '@/lib/types'

const BASE = '/api/authenticated/grouping-models'

export async function listModels(): Promise<{ models: GroupingModel[]; starter_concepts: string[] }> {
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

/** `threshold: null` resets it to the active scorer's default. */
export interface GroupPatch {
    slug?: string
    hidden?: boolean
    prompts?: string[]
    threshold?: number | null
    exclusive?: boolean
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

export type ModelPictureState = 'members' | 'unmatched'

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

export async function getMlStatus(): Promise<MlStatusCounts> {
    const {data} = await apiClient.get<MlStatusCounts>('/api/authenticated/ml/status')
    return data
}
