import { Extension } from "@tiptap/react";
import { getHighlightBgVar, getTextColorVar } from "@cloudnotes/ui";

/**
 * Adds Wolai block-level `textColor`, `bgColor`, `borderColor` attributes across text/list/quote blocks,
 * plus toggleable heading metadata (`isToggleable`, `collapsed`) on `heading` nodes.
 */
export const BlockAttributes = Extension.create({
  name: "blockAttributes",

  addGlobalAttributes() {
    return [
      {
        types: ["paragraph", "heading", "listItem", "taskItem", "blockquote"],
        attributes: {
          textColor: {
            default: null,
            parseHTML: (el) => el.getAttribute("data-text-color") || null,
            renderHTML: (attrs) => {
              if (!attrs.textColor || attrs.textColor === "default") return {};
              const colorVar = getTextColorVar(attrs.textColor);
              return {
                "data-text-color": attrs.textColor,
                style: colorVar ? `color: ${colorVar};` : undefined,
              };
            },
          },
          bgColor: {
            default: null,
            parseHTML: (el) => el.getAttribute("data-bg-color") || null,
            renderHTML: (attrs) => {
              if (!attrs.bgColor || attrs.bgColor === "default") return {};
              const bgVar = getHighlightBgVar(attrs.bgColor);
              return {
                "data-bg-color": attrs.bgColor,
                style: bgVar
                  ? `background-color: ${bgVar}; border-radius: 6px; padding: 2px 6px;`
                  : undefined,
              };
            },
          },
        },
      },
      {
        types: ["blockquote"],
        attributes: {
          borderColor: {
            default: null,
            parseHTML: (el) => el.getAttribute("data-border-color") || null,
            renderHTML: (attrs) => {
              if (!attrs.borderColor || attrs.borderColor === "default") return {};
              const c = getTextColorVar(attrs.borderColor);
              return {
                "data-border-color": attrs.borderColor,
                style: c ? `border-left-color: ${c};` : undefined,
              };
            },
          },
        },
      },
      {
        types: ["heading"],
        attributes: {
          isToggleable: {
            default: false,
            parseHTML: (el) => el.getAttribute("data-toggleable") === "true",
            renderHTML: (attrs) => (attrs.isToggleable ? { "data-toggleable": "true" } : {}),
          },
          collapsed: {
            default: false,
            parseHTML: (el) => el.getAttribute("data-collapsed") === "true",
            renderHTML: (attrs) => (attrs.collapsed ? { "data-collapsed": "true" } : {}),
          },
        },
      },
    ];
  },
});
