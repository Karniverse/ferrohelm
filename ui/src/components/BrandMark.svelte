<script>
  let { size = 20 } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 256 256"
  style="flex-shrink: 0; display: block;"
  aria-hidden="true"
>
  <path
    fill="var(--text)"
    d="M48 42H130A6 6 0 0 1 136 48V104A6 6 0 0 1 130 110H30A6 6 0 0 1 24 104V66Z"
  />
  <path
    fill="var(--accent)"
    d="M162 34H208L232 58V126A6 6 0 0 1 226 132H170L156 118V40A6 6 0 0 1 162 34Z"
  />
  <path
    fill="var(--text)"
    fill-rule="evenodd"
    d="M30 130H136L158 152H226A6 6 0 0 1 232 158V198L208 222H30A6 6 0 0 1 24 216V136A6 6 0 0 1 30 130ZM51 162H123A5 5 0 0 1 128 167V185A5 5 0 0 1 123 190H51A5 5 0 0 1 46 185V167A5 5 0 0 1 51 162ZM208 187A16 16 0 1 0 176 187A16 16 0 1 0 208 187Z"
  />
  <path
    fill="var(--border-strong)"
    d="M51 161.5H123A5.5 5.5 0 0 1 128.5 167V185A5.5 5.5 0 0 1 123 190.5H51A5.5 5.5 0 0 1 45.5 185V167A5.5 5.5 0 0 1 51 161.5Z"
  />
  <path
    fill="var(--accent)"
    d="M51 161.5H93A5 5 0 0 1 98 166.5V185.5A5 5 0 0 1 93 190.5H51A5.5 5.5 0 0 1 45.5 185V167A5.5 5.5 0 0 1 51 161.5Z"
  />
  <circle cx="192" cy="187" r="16.5" fill="var(--ok)" />
</svg>
