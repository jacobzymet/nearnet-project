declare module "bootstrap/js/dist/offcanvas" {
  export default class Offcanvas {
    static getInstance(element: Element): Offcanvas | null;
    static getOrCreateInstance(element: Element, config?: Record<string, unknown>): Offcanvas;
    hide(): void;
    show(): void;
  }
}
