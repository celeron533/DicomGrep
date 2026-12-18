<script setup lang="ts">
import { computed } from "vue";
import type { MessageKey } from "./locales/en";
import type { SearchCondition, SearchGroup, SearchNode } from "./searchExpression";

const props = defineProps<{
  node: SearchNode;
  path: number[];
  t: (key: MessageKey) => string;
  errorPath: string | null;
  errorKind: "tag_required" | "tag" | "empty_group" | "regex" | "expression" | null;
}>();
const emit = defineEmits<{
  "update:node": [node: SearchNode];
  "request-tag": [path: number[]];
}>();

const nodePath = computed(() => props.path.length
  ? `root.${props.path.map(index => index + 1).join(".")}`
  : "root");
const tagInvalid = computed(() => props.errorPath === nodePath.value
  && (props.errorKind === "tag_required" || props.errorKind === "tag"));
const valueInvalid = computed(() => props.errorPath === nodePath.value && props.errorKind === "regex");
const groupInvalid = computed(() => props.node.kind === "group"
  && props.errorPath === nodePath.value && props.errorKind === "empty_group");

function updateCondition(field: "tag" | "private_creator" | "value", event: Event) {
  if (props.node.kind !== "condition") return;
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) return;
  emit("update:node", { ...props.node, [field]: target.value });
}

function updateOperator(event: Event) {
  if (props.node.kind !== "group") return;
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) return;
  emit("update:node", { ...props.node, operator: target.value as SearchGroup["operator"] });
}

function updateChild(index: number, node: SearchNode) {
  if (props.node.kind !== "group") return;
  const children = [...props.node.children];
  children[index] = node;
  emit("update:node", { ...props.node, children });
}

function addCondition() {
  if (props.node.kind !== "group") return;
  emit("update:node", {
    ...props.node,
    children: [...props.node.children, { kind: "condition", tag: "", private_creator: "", value: "" }],
  });
}

function addGroup() {
  if (props.node.kind !== "group") return;
  emit("update:node", {
    ...props.node,
    children: [...props.node.children, { kind: "group", operator: "and", children: [] }],
  });
}

function removeChild(index: number) {
  if (props.node.kind !== "group") return;
  emit("update:node", {
    ...props.node,
    children: props.node.children.filter((_, childIndex) => childIndex !== index),
  });
}
</script>

<template>
  <fieldset v-if="node.kind === 'group'" class="expression-group" :class="{ 'expression-group-invalid': groupInvalid }"
            :data-expression-node-path="nodePath">
    <legend>
      <label>
        <span>{{ t("expressionGroup") }}</span>
        <select :value="node.operator" :aria-label="t('expressionGroup')" @change="updateOperator">
          <option value="and">{{ t("expressionAnd") }}</option>
          <option value="or">{{ t("expressionOr") }}</option>
        </select>
      </label>
    </legend>
    <div v-if="node.children.length" class="expression-children">
      <div v-for="(child, index) in node.children" :key="index" class="expression-child">
        <TagExpressionEditor
          :node="child"
          :path="[...path, index]"
          :t="t"
          :error-path="errorPath"
          :error-kind="errorKind"
          @update:node="updateChild(index, $event)"
          @request-tag="emit('request-tag', $event)"
        />
        <button type="button" class="expression-remove" :aria-label="t('expressionRemove')" @click="removeChild(index)">×</button>
      </div>
    </div>
    <p v-else class="expression-empty">{{ t("expressionAddToEmptyGroup") }}</p>
    <div class="expression-add">
      <button type="button" :data-expression-error-target="groupInvalid ? '' : undefined" @click="addCondition">{{ t("expressionAddCondition") }}</button>
      <button type="button" @click="addGroup">{{ t("expressionAddGroup") }}</button>
    </div>
  </fieldset>

  <div v-else class="expression-condition" :data-expression-node-path="nodePath">
    <label>
      <span>{{ t("dicomTag") }}</span>
      <span class="expression-tag-input">
        <input :value="node.tag" :aria-label="t('dicomTag')" :aria-invalid="tagInvalid ? 'true' : undefined"
               :data-expression-error-target="tagInvalid ? '' : undefined" @input="updateCondition('tag', $event)">
        <button type="button" :data-expression-tag="path.join('.')"
                :aria-label="t('tagDictionary')" @click="emit('request-tag', path)">…</button>
      </span>
    </label>
    <label>
      <span>{{ t("privateCreator") }}</span>
      <input :value="node.private_creator" :aria-label="t('privateCreator')" @input="updateCondition('private_creator', $event)">
    </label>
    <label>
      <span>{{ t("tagValue") }}</span>
      <input :value="node.value" :aria-label="t('tagValue')" :aria-invalid="valueInvalid ? 'true' : undefined"
             :data-expression-error-target="valueInvalid ? '' : undefined" @input="updateCondition('value', $event)">
    </label>
  </div>
</template>
