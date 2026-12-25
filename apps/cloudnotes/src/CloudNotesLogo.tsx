const logoUrl = new URL("./assets/logo.png", import.meta.url).href;

export function CloudNotesLogo({ size, alt = "" }: { size: number; alt?: string }) {
  return (
    <img
      src={logoUrl}
      alt={alt}
      width={size}
      height={size}
      draggable={false}
      className="block shrink-0 select-none object-contain"
    />
  );
}
