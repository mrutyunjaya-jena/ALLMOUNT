import { X } from "lucide-react";

interface ModalProps {
  open: boolean;
  title: string;
  onClose: () => void;
  children: React.ReactNode;
}

export function Modal({ open, title, onClose, children }: ModalProps) {
  if (!open) return null;
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-[1px]">
      <div
        className="mono-card w-full max-w-lg rounded-lg p-5 shadow-xl"
        style={{ backgroundColor: "var(--bg-card)" }}
      >
        <div className="mb-4 flex items-center justify-between border-b pb-3" style={{ borderColor: "var(--border-subtle)" }}>
          <h3 className="text-sm font-semibold tracking-tight">{title}</h3>
          <button
            onClick={onClose}
            className="rounded p-1 transition-colors hover:opacity-70"
            aria-label="Close"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}
