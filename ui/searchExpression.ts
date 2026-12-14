export type SearchCondition = {
  kind: "condition";
  tag: string;
  private_creator: string;
  value: string;
};

export type SearchGroup = {
  kind: "group";
  operator: "and" | "or";
  children: SearchNode[];
};

export type SearchNode = SearchCondition | SearchGroup;
