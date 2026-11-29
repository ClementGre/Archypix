import {keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient} from '@tanstack/react-query'
import {
    createGroup,
    createModel,
    deleteGroup,
    deleteModel,
    getMlStatus,
    getModel,
    type GroupPatch,
    listGroups,
    listModelPictures,
    listModels,
    mergeGroup,
    type ModelPatch,
    type ModelPictureState,
    type NewGroupBody,
    updateGroup,
    updateModel,
} from '@/api/grouping'
import {queryKeys} from '@/lib/constants'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import type {PictureVariant} from '@/lib/types'

export function useGroupingModels() {
    return useQuery({queryKey: queryKeys.groupingModels(), queryFn: listModels})
}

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

export function useModelPictures(modelId: string, group: string | null, state: ModelPictureState, variant: PictureVariant) {
    return useInfiniteQuery({
        queryKey: queryKeys.modelPictures(modelId, group, state, variant),
        placeholderData: keepPreviousData,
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
