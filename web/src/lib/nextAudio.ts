// Keep at most one speculative media element. The browser controls how many bytes it buffers.
export class NextAudio {
	#url: string | null = null;
	#audio: HTMLAudioElement | null = null;
	#timer: ReturnType<typeof setTimeout> | undefined;

	warm(url: string | null) {
		if (url === this.#url) return;
		this.clear();
		if (!url) return;

		const audio = new Audio();
		audio.preload = 'auto';
		this.#url = url;
		this.#audio = audio;
		audio.src = url;
		this.#timer = setTimeout(() => this.#release(), 20000);
	}

	take(url: string): HTMLAudioElement | null {
		const audio = this.#url === url && !this.#audio?.error ? this.#audio : null;
		if (audio) {
			clearTimeout(this.#timer);
			this.#audio = null;
			this.#url = null;
		}
		return audio;
	}

	clear() {
		this.#release();
		this.#url = null;
	}

	#release() {
		clearTimeout(this.#timer);
		if (!this.#audio) return;
		releaseAudio(this.#audio);
		this.#audio = null;
	}
}

export function releaseAudio(audio: HTMLAudioElement) {
	audio.pause();
	audio.removeAttribute('src');
	audio.load();
}

export function nearTrackEnd(time: number, duration: number) {
	return Number.isFinite(duration) && duration > 0 && duration - time <= 10;
}
