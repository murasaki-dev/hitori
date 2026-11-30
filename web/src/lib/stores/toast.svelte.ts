export type ToastKind = 'info' | 'success' | 'error';

export interface ToastItem {
	id: number;
	message: string;
	kind: ToastKind;
}

let seq = 0;

class ToastStore {
	items = $state<ToastItem[]>([]);

	push(message: string, kind: ToastKind = 'info') {
		const id = ++seq;
		this.items = [...this.items, { id, message, kind }];
		setTimeout(() => this.dismiss(id), kind === 'error' ? 6000 : 3600);
	}

	success(message: string) {
		this.push(message, 'success');
	}

	error(message: string) {
		this.push(message, 'error');
	}

	dismiss(id: number) {
		this.items = this.items.filter((t) => t.id !== id);
	}
}

export const toast = new ToastStore();
