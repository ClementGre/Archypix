import {useInfiniteQuery, useMutation, useQuery, useQueryClient} from '@tanstack/react-query'
import {
    createGroup,
    createModel,
    deleteGroup,
    deleteModel,
    dismissSuggestion,
    drawFace,
    editFace,
    flagUnknownFaces,
    getMlStatus,
    getModel,
    getPictureFaces,
    type GroupPatch,
    listGroups,
    listModelPictures,
    listModels,
    listSuggestions,
    mergeGroup,
    type ModelPatch,
    type ModelPictureState,
    type NewGroupBody,
    updateGroup,
    updateModel,
} from '@/api/grouping'
import {queryKeys} from '@/lib/constants'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import {useSettings} from '@/hooks/useSettings'
import {BUILT_IN_DEFAULTS} from '@/lib/models'
import type {ConceptDefaults, FaceChoice, PictureFaces, PictureVariant} from '@/lib/types'

export function useGroupingModels() {
    return useQuery({queryKey: queryKeys.groupingModels(), queryFn: listModels})
}

/** The concept / probe default thresholds in force on the instance (feature 40 §17). */
export function useConceptDefaults(): ConceptDefaults {
    return useGroupingModels().data?.thresholds ?? BUILT_IN_DEFAULTS
}

/** The user's *faces* setting (feature 40 §17): off hides every people surface. */
export function useFacesEnabled(): boolean {
    return useSettings().data?.faces_enabled ?? false
}

/** The people model, if it exists yet, and its groups. */
export function usePeopleGroups() {
    const {data} = useGroupingModels()
    const model = data?.models.find((m) => m.kind === 'people') ?? null
    const {data: groups = []} = useModelGroups(model?.id ?? null)
    return {model, groups}
}

export function usePictureFaces(pictureId: string | null, enabled = true) {
    const faces = useFacesEnabled()
    return useQuery({
        queryKey: queryKeys.pictureFaces(pictureId ?? ''),
        enabled: !!pictureId && faces && enabled,
        queryFn: () => getPictureFaces(pictureId!),
    })
}

/** A face write: the response is the re-solved faces; tags and boards follow through the pipeline. */
function useFaceWrite<V extends { pictureId: string }>(write: (v: V) => Promise<PictureFaces>) {
    const qc = useQueryClient()
    return useMutation({
        mutationFn: write,
        onSuccess: (faces, v) => {
            qc.setQueryData(queryKeys.pictureFaces(v.pictureId), faces)
            invalidatePicturesAndTags(qc)
        },
        // The cached faces may be stale (a concurrent edit, a re-analysis).
        onError: (_e, v) => void qc.invalidateQueries({queryKey: queryKeys.pictureFaces(v.pictureId)}),
    })
}

export const useEditFace = () =>
    useFaceWrite((v: { pictureId: string; faceId: string; person: FaceChoice }) => editFace(v.pictureId, v.faceId, v.person))

export const useDrawFace = () =>
    useFaceWrite((v: { pictureId: string; bbox: number[]; person: string | { new: string } }) => drawFace(v.pictureId, v.bbox, v.person))

export const useFlagUnknownFaces = () =>
    useFaceWrite((v: { pictureId: string }) => flagUnknownFaces(v.pictureId))

export function useGroupingModel(id: string | null) {
    return useQuery({
        queryKey: queryKeys.groupingModel(id ?? ''),
        enabled: !!id,
        queryFn: () => getModel(id!),
    })
}

/** Counts and covers trail the model routine, so an open board polls. */
export function useModelGroups(modelId: string | null) {
    return useQuery({
        queryKey: queryKeys.modelGroups(modelId ?? ''),
        enabled: !!modelId,
        queryFn: () => listGroups(modelId!),
        refetchInterval: 15_000,
    })
}

/** The board's suggestions trail the routine like its counts. */
export function useModelSuggestions(modelId: string | null) {
    return useQuery({
        queryKey: queryKeys.modelSuggestions(modelId ?? ''),
        enabled: !!modelId,
        queryFn: () => listSuggestions(modelId!),
        refetchInterval: 15_000,
    })
}

export function useDismissSuggestion() {
    const qc = useQueryClient()
    return useMutation({
        mutationFn: (v: { modelId: string; key: string }) => dismissSuggestion(v.modelId, v.key),
        onSuccess: (_r, v) => void qc.invalidateQueries({queryKey: queryKeys.modelSuggestions(v.modelId)}),
    })
}

export function useModelPictures(modelId: string, group: string | null, state: ModelPictureState, variant: PictureVariant) {
    return useInfiniteQuery({
        queryKey: queryKeys.modelPictures(modelId, group, state, variant),
        initialPageParam: 1,
        queryFn: ({pageParam}) =>
            listModelPictures(modelId, {group, state, page: pageParam as number, page_size: 50, thumbnail: variant}),
        getNextPageParam: (last) => (last.page * last.page_size < last.total ? last.page + 1 : undefined),
    })
}

export function useMlStatus() {
    return useQuery({queryKey: queryKeys.mlStatus(), queryFn: getMlStatus, refetchInterval: 60_000})
}

/** Every model or board write can re-derive tags (the routine, then the pipeline), so tags, pictures
 *  and the tagging services (a model delete removes its trees) are refreshed too. */
export function useGroupingMutations() {
    const qc = useQueryClient()
    const invalidate = () => {
        void qc.invalidateQueries({queryKey: ['tagging']})
        invalidatePicturesAndTags(qc)
    }
    return {
        createModel: useMutation({mutationFn: createModel, onSuccess: invalidate}),
        updateModel: useMutation({
            mutationFn: (v: { id: string; body: ModelPatch }) => updateModel(v.id, v.body),
            onSuccess: invalidate,
        }),
        deleteModel: useMutation({
            mutationFn: (v: { id: string; promoteTags: boolean }) => deleteModel(v.id, v.promoteTags),
            onSuccess: invalidate,
        }),
        createGroup: useMutation({
            mutationFn: (v: { modelId: string; body: NewGroupBody }) => createGroup(v.modelId, v.body),
            onSuccess: invalidate,
        }),
        updateGroup: useMutation({
            mutationFn: (v: { modelId: string; groupId: string; body: GroupPatch }) =>
                updateGroup(v.modelId, v.groupId, v.body),
            onSuccess: invalidate,
        }),
        mergeGroup: useMutation({
            mutationFn: (v: { modelId: string; groupId: string; into: string }) =>
                mergeGroup(v.modelId, v.groupId, v.into),
            onSuccess: invalidate,
        }),
        deleteGroup: useMutation({
            mutationFn: (v: { modelId: string; groupId: string }) => deleteGroup(v.modelId, v.groupId),
            onSuccess: invalidate,
        }),
    }
}
