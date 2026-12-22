<script lang="ts">
  let { label, text, value = $bindable(), min, max, step = 1 }: { label: string; text: string; value: number; min: number; max: number; step?: number } = $props();
</script>

<label>
  <span class="row"><span>{label}</span><span class="quiet num">{text}</span></span>
  <input type="range" {min} {max} {step} bind:value aria-valuetext={text} style:--at="{((value - min) / (max - min)) * 100}%" />
</label>

<style>
  label {
    display: grid;
    gap: 2px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    gap: var(--s-4);
    font-weight: 600;
  }
  .row .quiet {
    font-weight: 400;
  }
  input {
    appearance: none;
    width: 100%;
    height: 28px;
    margin: 0;
    background: none;
  }
  input::-webkit-slider-runnable-track {
    height: 4px;
    border-radius: 2px;
    background: linear-gradient(to right, var(--accent) var(--at), var(--fill-press) 0);
  }
  input::-webkit-slider-thumb {
    appearance: none;
    width: 20px;
    height: 20px;
    margin-top: -8px;
    border: 0.5px solid rgb(0 0 0 / 0.12);
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 4px rgb(0 0 0 / 0.3);
    transition: transform var(--motion-fast-spatial);
  }
  input:active::-webkit-slider-thumb {
    transform: scale(1.12);
  }
  input:focus-visible {
    outline-offset: 0;
    border-radius: 6px;
  }
</style>
