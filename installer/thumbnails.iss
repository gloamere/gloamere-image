// Registration is opt-in from the viewer. An ordinary upgrade leaves the fixed
// CLSID and the user's extension selection alone.
procedure RemoveThumbnailHandler(Extension, Provider: String);
var Key: String;
begin
  Key := 'Software\Classes\' + Extension + '\ShellEx\{E357FCCD-A995-4576-B01F-234630154E96}';
  if MatchesValue(Key, '', Provider) then begin
    DeleteMatching(Key, '', Provider);
    RegDeleteKeyIfEmpty(HKCU, Key);
  end;
end;

procedure RemoveOwnedThumbnails;
var Provider, ClassKey, ServerKey, DllPath: String; Isolation: Cardinal;
begin
  Provider := '{6F3A1C71-7C1E-4D2B-9E52-3B9E4C8A1D07}';
  ClassKey := 'Software\Classes\CLSID\' + Provider;
  ServerKey := ClassKey + '\InprocServer32';
  DllPath := ExpandConstant('{app}\gloamere_shell.dll');
  // Another installation of the same product may now own the class.
  if not MatchesValue(ServerKey, '', DllPath) then Exit;
  RemoveThumbnailHandler('.cr2', Provider); RemoveThumbnailHandler('.nef', Provider);
  RemoveThumbnailHandler('.arw', Provider); RemoveThumbnailHandler('.dng', Provider);
  RemoveThumbnailHandler('.heic', Provider); RemoveThumbnailHandler('.heif', Provider);
  RemoveThumbnailHandler('.avif', Provider); RemoveThumbnailHandler('.apng', Provider);
  RemoveThumbnailHandler('.pdf', Provider);
  // Earlier builds exposed additional formats without a decoder.
  RemoveThumbnailHandler('.psd', Provider); RemoveThumbnailHandler('.psb', Provider);
  RemoveThumbnailHandler('.eps', Provider); RemoveThumbnailHandler('.ai', Provider);
  RemoveThumbnailHandler('.cr3', Provider); RemoveThumbnailHandler('.raf', Provider);
  RemoveThumbnailHandler('.rw2', Provider); RemoveThumbnailHandler('.orf', Provider);
  RemoveThumbnailHandler('.pef', Provider); RemoveThumbnailHandler('.srw', Provider);
  RemoveThumbnailHandler('.jxl', Provider); RemoveThumbnailHandler('.tga', Provider);
  if not MatchesValue(ServerKey, '', DllPath) then Exit;
  DeleteMatching(ServerKey, 'ThreadingModel', 'Apartment');
  DeleteMatching(ServerKey, '', DllPath);
  if RegQueryDWordValue(HKCU, ClassKey, 'DisableProcessIsolation', Isolation) and
     (Isolation = 1) then RegDeleteValue(HKCU, ClassKey, 'DisableProcessIsolation');
  DeleteMatching(ClassKey, '', 'gloamere-image thumbnail provider');
  RegDeleteKeyIfEmpty(HKCU, ServerKey);
  RegDeleteKeyIfEmpty(HKCU, ClassKey);
end;
