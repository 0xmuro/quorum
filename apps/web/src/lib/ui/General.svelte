<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- App-wide settings: language, theme and shortcuts. Language names are in their own language
     with `lang`. -->
<script lang="ts">
	import { forgetFounderKey, founderKey } from '#lib/call/founder.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import { languageNames, type Choice } from '#lib/i18n/language.ts';
	import { appearance } from './appearance.svelte.ts';
	import { themes, type Theme } from './appearance.ts';
	import Icon from './Icon.svelte';
	import { keysOf, usesCommand } from './shortcuts.ts';

	const m = $derived(locale.m);
	const command = usesCommand(navigator.platform, navigator.userAgent);
	const choices: Choice[] = ['system', 'ru', 'en'];
	const shortcuts = $derived<[string, readonly string[]][]>([
		[m.general.keyMicrophone, keysOf('microphone', command)],
		[m.general.keyCamera, keysOf('camera', command)],
		[m.general.keyClose, ['Esc']]
	]);

	// Read when the window is created and on the user's own actions.
	let keyKept = $state(founderKey() !== null);

	function forget() {
		forgetFounderKey();
		keyKept = false;
	}

	const themeWord = (theme: Theme) =>
		theme === 'system'
			? m.general.system
			: theme === 'light'
				? m.general.light
				: m.general.dark;
</script>

<section class="sheet__group" aria-labelledby="language-title">
	<h3 id="language-title">{m.general.language}</h3>
	<fieldset class="devices__kind">
		<legend class="visually-hidden">{m.general.language}</legend>
		{#each choices as choice (choice)}
			<label class="choice">
				<input
					type="radio"
					name="language"
					data-testid="language-{choice}"
					checked={locale.choice === choice}
					onchange={() => locale.choose(choice)}
				/>
				<Icon name="check" />
				{#if choice === 'system'}
					<span>{m.general.system}</span>
				{:else}
					<span lang={choice}>{languageNames[choice]}</span>
				{/if}
			</label>
		{/each}
	</fieldset>
</section>
<section class="sheet__group" aria-labelledby="theme-title">
	<h3 id="theme-title">{m.general.theme}</h3>
	<fieldset class="devices__kind">
		<legend class="visually-hidden">{m.general.theme}</legend>
		{#each themes as theme (theme)}
			<label class="choice">
				<input
					type="radio"
					name="theme"
					data-testid="theme-{theme}"
					checked={appearance.theme === theme}
					onchange={() => appearance.choose(theme)}
				/>
				<Icon name="check" /><span>{themeWord(theme)}</span>
			</label>
		{/each}
	</fieldset>
</section>
<section class="sheet__group sheet__group--wide" aria-labelledby="keys-title">
	<h3 id="keys-title">{m.general.keys}</h3>
	<dl class="keys">
		{#each shortcuts as [word, keys] (word)}
			<div>
				<dt>{word}</dt>
				<dd>
					{#each keys as key, index (index)}
						{#if index > 0}+{/if}<kbd>{key}</kbd>
					{/each}
				</dd>
			</div>
		{/each}
	</dl>
</section>
{#if keyKept}
	<section class="sheet__group sheet__group--wide">
		<button type="button" class="button" data-testid="founder-forget" onclick={forget}>
			{m.founder.forget}
		</button>
	</section>
{/if}
