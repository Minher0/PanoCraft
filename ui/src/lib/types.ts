export interface BusyState {
  label: string;
  progress: number;
  modal: boolean;
  cancellable: boolean;
}

export type Runner = <T>(label: string, f: () => Promise<T>, opts?: { modal?: boolean; cancellable?: boolean }) => Promise<T | undefined>;
