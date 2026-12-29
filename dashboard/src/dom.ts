export const MOBILE_BREAKPOINT_PX = 992;

type ElementPredicate<T extends Element> = (element: Element) => element is T;

const isHtmlElement = (element: Element): element is HTMLElement => element instanceof HTMLElement;
const isInputElement = (element: Element): element is HTMLInputElement =>
  element instanceof HTMLInputElement;
const isSelectElement = (element: Element): element is HTMLSelectElement =>
  element instanceof HTMLSelectElement;
const isCanvasElement = (element: Element): element is HTMLCanvasElement =>
  element instanceof HTMLCanvasElement;
const isButtonElement = (element: Element): element is HTMLButtonElement =>
  element instanceof HTMLButtonElement;
const isTableSection = (element: Element): element is HTMLTableSectionElement =>
  element instanceof HTMLTableSectionElement;
const isTableRowElement = (element: Element): element is HTMLTableRowElement =>
  element instanceof HTMLTableRowElement;
const isDivElement = (element: Element): element is HTMLDivElement => element instanceof HTMLDivElement;
const isSvgElement = (element: Element): element is SVGElement => element instanceof SVGElement;

function requireElement<T extends Element>(id: string, predicate: ElementPredicate<T>): T {
  const element = document.getElementById(id);
  if (element === null || !predicate(element)) {
    throw new Error(`Missing or invalid DOM element #${id}`);
  }
  return element;
}

export const $ = (id: string): HTMLElement => requireElement(id, isHtmlElement);
export const $input = (id: string): HTMLInputElement => requireElement(id, isInputElement);
export const $select = (id: string): HTMLSelectElement => requireElement(id, isSelectElement);
export const $canvas = (id: string): HTMLCanvasElement => requireElement(id, isCanvasElement);
export const $button = (id: string): HTMLButtonElement => requireElement(id, isButtonElement);
export const $tbody = (id: string): HTMLTableSectionElement => requireElement(id, isTableSection);
export const $div = (id: string): HTMLDivElement => requireElement(id, isDivElement);
export const $svg = (id: string): SVGElement => requireElement(id, isSvgElement);

export function optionalElement(id: string): HTMLElement | null {
  const element = document.getElementById(id);
  return element !== null && isHtmlElement(element) ? element : null;
}

export function eventTargetValue(event: Event): string {
  const target = event.target;
  if (
    target instanceof HTMLInputElement ||
    target instanceof HTMLSelectElement ||
    target instanceof HTMLTextAreaElement
  ) {
    return target.value;
  }
  throw new Error("Event target does not have a form value");
}

export function eventTargetInput(event: Event): HTMLInputElement {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    throw new Error("Event target is not an input element");
  }
  return target;
}

export function closestElement<T extends Element>(
  target: EventTarget | null,
  selector: string,
  predicate: ElementPredicate<T>
): T | null {
  let element: Element | null = null;
  if (target instanceof Element) {
    element = target;
  } else if (target instanceof Node) {
    element = target.parentElement;
  }
  if (element === null) return null;
  const match = element.closest(selector);
  return match !== null && predicate(match) ? match : null;
}

export const isTableRow = (element: Element): element is HTMLTableRowElement =>
  isTableRowElement(element);
export const isDiv = (element: Element): element is HTMLDivElement => isDivElement(element);
export const isSvg = (element: Element): element is SVGElement => isSvgElement(element);

export function inputNumber(id: string): number {
  return Number($input(id).value);
}

export function inputText(id: string): string {
  return $input(id).value.trim();
}

export function selectValue(id: string): string {
  return $select(id).value;
}

export interface ElementOptions {
  className?: string;
  text?: string;
  title?: string;
  attrs?: Record<string, string>;
}

export type ElementChild = Node | string | null | undefined | false;

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  options: ElementOptions = {},
  children: ElementChild[] = []
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (options.className !== undefined) node.className = options.className;
  if (options.text !== undefined) node.textContent = options.text;
  if (options.title !== undefined) node.title = options.title;
  if (options.attrs !== undefined) {
    for (const [name, value] of Object.entries(options.attrs)) {
      node.setAttribute(name, value);
    }
  }
  for (const child of children) {
    if (child !== null && child !== undefined && child !== false) node.append(child);
  }
  return node;
}

const SVG_NS = "http://www.w3.org/2000/svg";

export function svgEl<K extends keyof SVGElementTagNameMap>(
  tag: K,
  attrs: Record<string, string | number> = {}
): SVGElementTagNameMap[K] {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [name, value] of Object.entries(attrs)) {
    node.setAttribute(name, String(value));
  }
  return node;
}

export function setSvgAttrs(
  node: Element,
  attrs: Record<string, string | number | null | undefined>
): void {
  for (const [name, value] of Object.entries(attrs)) {
    if (value === null || value === undefined) {
      node.removeAttribute(name);
    } else {
      node.setAttribute(name, String(value));
    }
  }
}

export function setCssPosition(
  element: HTMLElement | SVGElement,
  name: string,
  value: string
): void {
  element.style.setProperty(name, value);
}

/** Delegate events once per table and use the latest render callback. */
export function rowSelection(selector: string) {
  type Activate = (row: HTMLTableRowElement) => void;
  const handlers = new WeakMap<HTMLElement, Activate>();
  return (tbody: HTMLElement, activate: Activate): void => {
    const listening = handlers.has(tbody);
    handlers.set(tbody, activate);
    if (listening) return;

    function select(event: MouseEvent | KeyboardEvent): void {
      const row = closestElement(event.target, selector, isTableRow);
      if (!row) return;
      if (event.type === "keydown") event.preventDefault();
      handlers.get(tbody)?.(row);
    }
    tbody.addEventListener("click", select);
    tbody.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") select(event);
    });
  };
}
