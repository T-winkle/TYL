interface SwitchProps {
  checked: boolean;
  disabled?: boolean;
  label: string;
  description?: string;
  title?: string;
  engineId?: string;
  onChange: (checked: boolean) => void;
}

export const SWITCH_SLIDE_MS = 220;

export function Switch(props: SwitchProps) {
  return (
    <label class="switch" title={props.title} style={{ "--switch-slide-duration": `${SWITCH_SLIDE_MS}ms` }}>
      <input
        type="checkbox"
        role="switch"
        aria-label={props.label}
        aria-describedby={props.description}
        data-engine-control={props.engineId}
        disabled={props.disabled}
        checked={props.checked}
        onChange={(event) => props.onChange(event.currentTarget.checked)}
      />
      <span class="switch-track" aria-hidden="true"><span class="switch-thumb" /></span>
    </label>
  );
}
