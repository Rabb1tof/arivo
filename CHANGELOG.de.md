# Arivo-Versionsverlauf

<!-- arivo-notes-v1 de -->

[English](CHANGELOG.md) · [Русский](CHANGELOG.ru.md) · **Deutsch**

## v0.20.0-rc.3

- Die SSH-Seite vergleicht den aktiven Port, die OpenSSH-Einstellungen und die Fail2ban-Regel. Korrigieren Sie den Schutz einzeln oder zusammen mit dem SSH-Port. Bestätigen Sie den Test innerhalb von 3 Minuten mit einer neuen Anmeldung. Halten Sie den Notzugang offen und prüfen Sie die externe Firewall.
- Arivo erkennt eine einzelne Dual-Stack-Konfiguration für ssh.socket und gemischte Schreibweisen von OpenSSH-Direktiven. Unbekannte Regeln bleiben schreibgeschützt. Beim Update von Arivo bleiben SSH und Fail2ban unverändert.
- Benachrichtigungen nennen Server, Ereignis und nächsten Schritt. SSH-Meldungen enthalten die Anmeldemethode, sofern bekannt. Sprache und Zeitzone lassen sich pro Empfänger einstellen. Zeitpläne und Texte in der Warteschlange bleiben erhalten.
- Das Traefik Dashboard öffnet sich auf einer eigenen Seite mit Ihrer Arivo-Sitzung. Eine eigene Domain auf dem Panel-Server führt nach der Anmeldung zurück zum Dashboard. Der Lesezugriff setzt die Proxy-Berechtigung für diesen Server voraus.
- Der Browser speichert Ihre Anzeigesprache für die Anmeldung und weitere Tabs. Offene Formulare und die Einstellungen der Benachrichtigungen bleiben beim Sprachwechsel erhalten.
- Kurzlebige systemd-Dienste lösen keine wiederholte Vollprüfung aller Unit-Dateien und Docker-Container mehr aus. Arivo verfolgt Änderungen und gleicht den Bestand regelmäßig vollständig ab.
- Vorabversion zum Testen. Sichern Sie Konfiguration, Datenbank und Anwendungsdaten. Aktualisieren Sie zuerst das Panel, dann Agenten und Executor. Schließen Sie eine laufende SSH-Wiederherstellung vor dem Versionswechsel ab. Die Rückkehrbeschränkungen aus 0.20.0-rc.1 gelten weiterhin.

## v0.20.0-rc.2

- Beim Abruf aktueller SSH-Ereignisse durchsucht Arivo nicht mehr bei jeder Abfrage alle Dienstnamen im Journal. Das reduziert regelmäßige CPU-Spitzen auf Servern mit umfangreichem Journal.
- Das Panel reiht gleichzeitige Anfragen nach Dateien der Oberfläche in eine Warteschlange ein. Bei einer Unterbrechung können Sie die Seite ohne F5 erneut laden. Beim Wiederverbinden werden Änderungen nicht wiederholt.
- Unter „Übersicht → Schnellzugriff“ finden Sie Serverwerkzeuge, Schlüssel und Updates. Im Projektkopf steht die Instanzauswahl neben dem Projektnamen. Die Schaltflächen für den Dienst sind ausgerichtet.
- Die Anzeigesprache wählen Sie in der Seitenleiste. Die Anmeldung und die Ersteinrichtung haben eine kompakte Sprachauswahl. Jedes Benachrichtigungsziel behält seine eigene Sprache.
- Update-Hinweise nennen das Ziel und bekannte Versionen, beschreiben die Änderungen und zeigen den Weg zur Prüfung. Bei offiziellen Arivo-Versionen können geprüfte Auszüge und ein Link erscheinen. Bereits eingereihte Nachrichten behalten ihren Text.
- Vorabversion zum Testen. Sichern Sie Konfiguration, Panel-Datenbank und App-Daten. Aktualisieren Sie zuerst das Panel, dann Agenten und Ausführungsdienste. Die SSH-Optimierung gilt für jeden aktualisierten Server. Die Einschränkungen für die Rückkehr von 0.20.0-rc.1 gelten weiterhin.

## v0.20.0-rc.1

- Vorabversion zum Testen. Sichern Sie Konfiguration, Datenbank des Panels und App-Daten. Aktualisieren Sie zuerst das Panel, dann Agenten und Ausführungsdienste. Die Rückkehr zu einer Version ohne Unterstützung für gespeicherte Image-Tags ist gesperrt, solange die aktuelle oder vorherige App-Version einen solchen Tag verwendet.
- Wählen Sie bei unterstützten Vorlagen einen Image-Tag pro Instanz. Bei neuen Installationen schlägt Arivo nach Möglichkeit latest vor. Die Prüfung findet neue Versionen oder geänderte Images mit demselben Tag. Prüfen und bestätigen Sie die genauen Images vor dem Wechsel. Geplante Prüfungen installieren nichts.
- Zusammengehörige App-Images werden gemeinsam aktualisiert. Andere Dienste behalten bei einem reinen Image-Update ihre Images. Ein Tag-Wechsel ohne Image-Wechsel erfordert keinen Neustart. Ein App-Rollback stellt die vorige Image-Auswahl wieder her. Bei geänderten Daten kann eine geprüfte Sicherung erforderlich sein.
- Neue Immich-Installationen speichern PostgreSQL-19-Daten im benannten Volume. Prüfen Sie vor dem Containerwechsel den Speicherort und testen Sie die Wiederherstellung. Arivo prüft bei erneuter Nutzung von Datenbank-Volumes die gespeicherten Versionen. Ältere Arivo-Versionen können diese Einträge nicht lesen.
- Prüfen und bearbeiten Sie unter Netzwerk → Proxy die Traefik-Routen eines Servers. Wählen Sie HTTP-Pfade, TLS-Durchleitung per SNI oder eigene TCP- und UDP-Ports. Der Inhaber kann einzelne externe Dienstports ohne Dienstverwaltung freigeben. Dafür benötigt der Server network und route-targets.
- Wählen Sie für eine externe oder aus einer Vorlage installierte Instanz von 3x-ui eine Arivo-Website auf derselben Domain und TCP 443. Tragen Sie die angezeigte interne HTTPS-Adresse als target in 3x-ui ein. Verwalten Sie VLESS REALITY und seine Benutzer in 3x-ui.
- Traefik Dashboard ist ab Werk aus und erfordert eine Arivo-Sitzung mit Proxy-Leserechten. Eine eigene Domain auf dem Panel-Server leitet zur bestätigten Panel-Adresse weiter. Vor der Rückkehr zu 0.19 entfernen Sie die Editorregeln, widerrufen Sie Portfreigaben, deaktivieren Sie das Dashboard und prüfen Sie die lokalen Rechte.

## v0.19.0-rc.1

- Vorabversion zum Testen. Sichern Sie Konfiguration und Datenbank separat. Aktualisieren Sie zuerst das Panel, dann Agenten und Ausführungsdienste. Prüfen Sie jeden Server mit sudo arivo settings --show. Die manuelle Rückkehr behält Rechte und SSH-Einstellungen bei. Sie ist gesperrt, wenn die Kompatibilität mit der älteren Version unklar ist.
- Neue Panels nutzen standardmäßig basic für App-Installation, Start, Stopp, Neustart, Updates, Rollback, App-Protokolle, manuelle Sicherungen, Git, Registrys und Überwachung. Neue Agenten beobachten standardmäßig nur. Bei Updates und einer erneuten Installation bleiben die Rechte erhalten. Bei Sperren sehen Sie den Grund und den nächsten Schritt.
- Wählen Sie Englisch, Russisch oder Deutsch für Ihr Konto und getrennt für jeden Benachrichtigungskanal. Neue Konten starten auf Englisch. Bei erneuter Zustellung bleibt die ursprüngliche Sprache erhalten. Die englischen und russischen Anleitungen verlinken jeweils auf dasselbe Thema.
- Mit ssh-admin können Inhaber per HTTPS auf unterstützten Servern SSH-Port und Anmeldeverfahren ändern. Lassen Sie Sitzung und alten Port offen. Prüfen Sie Firewall und Wiederherstellungskonsole. Melden Sie sich separat als gewählter Administrator per SSH an und bestätigen Sie binnen 3 Minuten. Sonst wird die Änderung zurückgenommen.
- Aktivieren Sie unter der Glocke SSH-Meldungen pro Server. Mit „Jede erfolgreiche Anmeldung mit Namen“ sehen Sie wiederholte Anmeldungen von derselben IP-Adresse. Auch externe Empfänger sehen Benutzernamen, sofern bekannt. Der SSH-Schutz warnt, wenn sich der Port der Fail2ban-Regel vom tatsächlichen SSH-Port unterscheidet.
- Prüfen Sie Docker-Container, Portzuordnungen und Einbindungen. Vergleichen Sie Protokolle mehrerer Container und ordnen Sie Ereignisse den Vorgängen zu. Die Überwachung zeigt Last, Startverhalten und Messlücken. Die Startdiagnose hilft bei Problemen mit Konfiguration, Git, Registrys und DNS.
- Mit compose-link können Inhaber ein geprüftes externes Compose-Projekt mit dem Panel verknüpfen. Das Verknüpfen und Lösen der Verknüpfung lassen Container und Daten unverändert. Prüfen Sie vor einer separaten Bereitstellung Quelldateien, Speicher und Sicherungen.

## v0.18.1-rc.2

- Vorabversion für Testinstallationen. Sichern Sie Konfiguration und Datenbank des Panels separat. Aktualisieren Sie zuerst das Panel, dann Agenten und Ausführungsdienste. Das Format der lokalen Berechtigungen hat sich geändert. Die integrierte manuelle Rückkehr zu 0.18.1-rc.1 ist nicht möglich.
- Um die dpkg-Konfiguration aller entpackten Pakete abzuschließen, sind die Berechtigungen packages und dpkg-recovery sowie eine eigene Bestätigung des Inhabers erforderlich. Beim Update bleibt die neue Berechtigung aus. Prüfen Sie jeden Knoten mit sudo arivo settings --show.
- Arivo speichert das Wartungsfenster für Pakete, seinen Status und den Protokolleintrag zusammen. Schlägt das Speichern nach Annahme eines Befehls fehl, zeigt das Panel Ergebnis und Warnung an. Fehlt die Antwort auf einen Neustart, prüfen Sie vor einem erneuten Versuch den Server.
- Traefik kann das Zugriffsprotokoll ohne Neustart erneut öffnen. Arivo gibt bereits gelesene Bereiche frei und meldet Lücken beim Verlust neuer Einträge. In der Bereinigung können Sie lange Listen von Docker-Images durchblättern.
- Bei beschädigten Metadaten eines restic-Snapshots bleiben intakte Sicherungen nutzbar. Die automatische Löschung nach Aufbewahrungsregeln pausiert bis zum vollständigen Abgleich. Vom gewählten Archiv hängt ab, ob Sie eine Testinstanz behalten können.
- Bei einem Portwechsel prüft Arivo die tatsächlichen Portbindungen der Container. Vor dem Umzug prüft es Serverkompatibilität, Images und den Startbefehl des systemd-Dienstes. Wird die Wiederherstellung nach einer Neuinstallation unterbrochen, führen Sie sudo arivo update status aus und prüfen Sie das Ergebnis.
- Einladungen für Agenten, erneute Versuche freigegebener Aufgabenänderungen und Lesebestätigungen in mehreren Tabs wurden korrigiert. Nach einem Neustart setzt das Panel die Zustellung je Empfänger fort. Geplante Prüfungen berücksichtigen die Serverauslastung.

## v0.18.1-rc.1

- Vorabversion mit Korrekturen für 0.18.0-rc.2. Sichern Sie Konfiguration und Datenbank des Panels vor dem Update separat. Aktualisieren Sie zuerst das Panel, dann Agenten und Ausführungsdienste. Das Format des Sicherungsindex hat sich geändert. Die manuelle Rückkehr zu 0.18.0-rc.2 ist gesperrt.
- Bei unvollständigem restic-Index schützt das Panel frühere Sicherungen vor automatischer Löschung. Wurde ein Snapshot erstellt, seine Prüfung aber nicht beendet, können Sie ihn ohne erneutes Kopieren abgleichen und prüfen.
- Unter Wartung → Updates → Systempakete sehen Sie das Ergebnis eines teilweisen APT-Updates. Bei nicht konfigurierten Paketen kann der Inhaber den Plan prüfen und den Abschluss der dpkg-Konfiguration gesondert bestätigen. Systemdienste können neu starten.
- Beim Verbinden eines Agenten sehen Sie den erforderlichen Port und Hinweise zu UFW. Ein volles SSH-Protokoll behält die letzten Anmeldungen. Meldungen berücksichtigen Serien abgeschlossener Versuche mit unbekanntem Benutzernamen.
- Beim Festlegen von Protokollgrenzen für Docker und Compose bleibt die Neustartrichtlinie erhalten. Korrigiert wurden die Image-Auswahl für zugehörige Dienste, die Prüfung belegter Ports, der Domainwechsel und der Umzug von Hintergrundanwendungen.
- Die Bereinigung kennzeichnet unvollständige Listen und ermöglicht das Weiterblättern. Überschneidungen von Zeitplänen, die Prüfung der Datenträgerbelegung und die Zustellung von Meldungen wurden korrigiert. Fehlt die Antwort auf ein Knotenupdate, prüft das Panel den letzten Versuch.
- Das Zugriffsprotokoll berücksichtigt die tatsächliche Route. Warnt das Panel vor dem alten Traefik-Format, planen Sie das Aus- und erneute Einschalten der Erfassung ein. Der Proxy kann kurz neu starten.

## v0.18.0-rc.2

- Kumulative Vorabversion. Sichern Sie Konfiguration und Datenbank des Panels separat. Aktualisieren Sie zuerst das Panel, dann die Agenten. Eine Änderung am Datenformat verhindert die manuelle Rückkehr zu rc.1.
- Prüfen Sie nach dem Update bei bestehenden Sicherungsaufgaben Instanz, Ziel und Ausfallzeit. Speichern aktiviert zuvor aktive Zeitpläne wieder. Wählen Sie bei pausierten Aufgaben auch „Fortsetzen“. Eine namensgleiche Neuinstallation erbt keine Stoppfreigabe. Bei Prüffehlern bleibt die letzte geprüfte Sicherung erhalten.
- Wartung → Datenträger und Bereinigung umfasst Systemjournal, rotierte Protokolle, APT-Cache und App-Ordner. Prüfen Sie die Liste vor dem Speichern. Aktivieren Sie für neue Quellen nach einem Update host-cleanup lokal mit sudo arivo settings. Die bisherige automatische Bereinigung lässt neue Quellen aus.
- Für die automatische Löschung sieht der Inhaber bisherige und neue Fristen, Ordner und Zeiten. Eine Regeländerung macht die bisherige Freigabeliste ungültig. Arbeitsordner älterer App-Versionen bleiben bei zusätzlichen Dateien erhalten.
- Die Containerkarte zeigt Protokollgrenzen für Docker und Compose. Änderungen gelten ab der bestätigten Bereitstellung. Überarbeitet wurden der Start von Diensten mit langen Namen, die Image-Auswahl und die Prüfung von Hintergrundaufgaben beim Umzug.
- Auf der Linux-Benutzerkarte gibt es „SSH-Schlüssel hinzufügen“. Nach der Vorbereitung des ersten Schlüssels können Sie den Zugriff in einem eigenen Schritt freigeben. Der Verbindungsbefehl nutzt IP-Adresse und Port. Das Webterminal erklärt, was zur Anmeldung fehlt. SSH-Benachrichtigungen werden häufiger aktualisiert.
- Das Protokoll fasst ähnliche Anfragen in aufklappbaren Gruppen zusammen. Client-Erkennung und Speicherung der User-Agent-Zeichenfolge lassen sich getrennt aktivieren. Interne Meldungen des Ausführungsdienstes können Sie ausblenden.
- Ein Klick auf den Hintergrund schließt Dialoge. Korrigiert wurden die Anordnung der TCP-Schaltflächen, die Aktualisierung der Rechte ohne Neuladen des Tabs, die Prüfung offener Vorgänge und die Zustellung von Meldungen nach einer Pause.
- Die erste Bereitstellung aus Git verwendet den geprüften Commit. Nach einem Compose-Stopp für eine Sicherung prüft Arivo die Routen zu laufenden Containern. Sie können eine bestehende Sicherung erneut prüfen, ohne einen neuen Snapshot zu erstellen.

## v0.18.0-rc.1

- Eine kumulative Vorabversion auf Basis von 0.17.0. Aktualisieren Sie erst das Panel, dann die Agenten. Erweiterte SSH-Einstellungen sind nach dem Update deaktiviert. Rufen Sie auf dem betreffenden Server sudo arivo settings auf und wählen Sie die benötigten Berechtigungen.
- Die Serverauswahl steht jetzt oben im Menü. Unter „Server“ gelangen Sie direkt zu Linux-Benutzern und -Gruppen, SSH-Schlüsseln, Diensten und Komponenten. Vor der Bestätigung sehen Sie, ob Agentenverbindungen zugelassen sind und welche Folgen das Abschalten hat.
- Sie können das Panel auch unter „Über das Panel“ aktualisieren. Auf dem Desktop öffnen sich Benachrichtigungen rechts. Die Panoramaansicht verwendet das Originalbild ohne Zwischenskalierung.
- SSH unterstützt jetzt benannte Schlüssel mit Ablaufdatum und IP-Beschränkung, die Schlüsselerzeugung auf dem Gerät des Empfängers, Profilschlüssel, einmalige Einladungen und die Prüfung von Zuweisungen auf mehreren Servern.
- Passwortanmeldung und Linux-Passwort werden getrennt eingerichtet. Bestätigen Sie Änderungen an unterstützten OpenSSH-Einstellungen innerhalb von drei Minuten durch eine neue Anmeldung. Andernfalls stellt der Server selbstständig die bisherigen Einstellungen wieder her.
- Zweiter Faktor, Fail2ban-Schutz, Benachrichtigungen und Webterminal haben eigene Einstellungen. Das Webterminal erfordert HTTPS und die erlaubte Passwortanmeldung eines über Arivo erstellten normalen Benutzers. Im eigenen SSH-Client bleibt die Anmeldung mit Schlüssel möglich.
- Prüfen Sie vorhandene Sicherungen und bestätigen Sie Zeitpläne ohne Angaben zu Speicherziel oder Ausfallzeit erneut. Die Archive bleiben erhalten. Für die manuelle Rückkehr zur vorherigen Panel-Version benötigen Sie ein geprüftes Paar aus Programm und Datensnapshot.
- Veraltete Bestätigungen im Editor und beim Kopieren wurden korrigiert. Vor dem Stopp der Quelle prüft Arivo die Veröffentlichung auf dem neuen Knoten. Gleichen Sie offene Vorgänge vor der Bereinigung ab.
- Das Überspringen eines Updates gilt für ein bestimmtes Image und einen bestimmten Dienst. Unvollständige Containerdaten sind gekennzeichnet. Bei getrennten Knoten pausieren die Prüfungen.

## v0.17.0-rc.1

- Diese kumulative Vorabversion enthält persönliche Vorlagen, Startprofile und Netzwerkanwendungen aus den Phasen 0.15 und 0.16. Dafür gibt es keine separaten Installationsversionen.
- Bei der Erstinstallation wählen Sie „Alles erlauben“, manuelle Verwaltung, das App-Profil oder einzelne Berechtigungen. Optional ist ein Paket mit Docker, Compose, Buildx, Git, SSH-Client, restic und smartmontools verfügbar.
- Prüfen Sie nach dem Update die Berechtigungen auf jedem Knoten mit sudo arivo settings. Neue Funktionen sind standardmäßig aus. Aktivieren Sie clients, um nach dem Update auf die Clients von Outline und Headscale zuzugreifen.
- Neue API- oder MCP-Schlüssel gelten standardmäßig 90 Tage. Bei geänderten Startbedingungen sieht der Inhaber vor der Bestätigung Befehle, Volumes und Adressen. Die automatische Bereitstellung prüft den aktuellen Branch und die bereits freigegebenen Einstellungen.
- Aktualisieren Sie die Version und ändern Sie den Startmodus in zwei getrennten Schritten. Die manuelle Rückkehr zu einer kompatiblen Binärdatei erhält aktuelle Konten, Rechte und Aufgaben. Der Notfall-Snapshot des Panels liegt getrennt von den restic-Daten.
- Vor der Bereinigung prüft Arivo die ausgewählten Dateien. Die letzte geprüfte Sicherung bleibt erhalten, bis die nächste erfolgreich geprüft wurde. Bei unklarem Umzugsergebnis bleiben die Ziel-Volumes bestehen.
- Die Freigabe für einen erneuten Updateversuch gilt für einen bestimmten Schritt und Server. Die Prüfung unterscheidet den Stand der Quellen, Tag-Inhalte, kompatible Versionen und Hauptversionen.
- Eine pausierte Aufgabe bleibt bei der Bearbeitung angehalten. Nach einem Verbindungsabbruch gleicht das Panel das Platzierungsergebnis mit dem Agenten ab. Nach einem unterbrochenen Löschvorgang können Sie die Reste prüfen und das weitere Vorgehen festlegen.
- Ungelesene Benachrichtigungen werden schneller gezählt und wiederholte Abfragen des Messwertverlaufs beschleunigt. Für laufende Dienste und Datenträger nutzt Arivo die vom Server bestätigten Daten.
- Die Karten von Outline und Headscale haben jetzt die Schaltfläche „Clients“. In Outline können Sie Schlüssel ausstellen und widerrufen. In Headscale können Sie Benutzer anlegen, für 10 Minuten gültige Einladungen ausstellen und widerrufen sowie einzelne Geräte trennen.
- Nur der Inhaber sieht den neuen Schlüssel, und zwar einmal. Fehlt die Antwort, empfiehlt das Panel einen Abgleich mit der Clientliste. Das Geheimnis erscheint weder im Protokoll noch in der Antwort an den anfragenden Agenten.
- Für die Clientverwaltung über API und MCP gibt es einen eigenen Berechtigungsbereich. Der Inhaber prüft Server, Empfänger und Folgen, bevor er Änderungen bestätigt.

### Netzwerkvorlagen

- Der Katalog umfasst jetzt 24 Apps. Neu sind Headscale mit HTTPS-Prüfung und AdGuard Home mit eigenen Einstellungen für zugelassene DNS-Clients.
- Wählen Sie für DNS eine private IPv4-Adresse. Arivo prüft Port 53 für TCP und UDP, sich überschneidende Netze und Konflikte mit anderen Diensten. System-DNS und UFW-Regeln werden nicht automatisch geändert.
- Integrierte Netzwerkvorlagen prüfen das genaue Image. Die Schnittstelle und die erlaubten Netze bleiben an den gewählten Server gebunden und werden nicht in persönliche Vorlagen kopiert.
- Der Katalog erscheint in zwei signierten Varianten. Das Panel prüft die Versionskompatibilität und Signatur. Für ältere Versionen bleibt der Katalog mit 22 Apps verfügbar.

### Persönliche Vorlagen und Startprofile

- Öffnen Sie die Instanzkarte und wählen Sie „Als Vorlage speichern“. Unter Vorlagen → Meine können Sie den Inhalt prüfen und eine unabhängige Instanz erstellen. Geben Sie Geheimnisse, Adressen und Zugangsdaten erneut ein.
- Der Assistent „Aus Git“ schlägt anhand der Projektdateien Befehle und Starteinstellungen vor. Er unterstützt Python und FastAPI, Node.js, .NET, statische Websites und Hintergrundprozesse.
- Der Assistent prüft die Werkzeuge für das gewählte Profil und bietet die Installation verfügbarer Pakete über das Panel an. Für eine gewöhnliche statische Website richtet Arivo bei Bedarf Caddy ohne Proxywechsel ein.
- Für einen Telegram- oder Discord-Bot können Sie Polling ohne Portfreigabe wählen. Bei einem Webhook fordert das Panel Sie auf, die eingehende Adresse zu prüfen.
- Über API und MCP können Sie den Zugriff auf persönliche Vorlagen getrennt erlauben und unterstützte Profile abrufen. Die automatische Erkennung führt keinen Code aus dem Repository aus.

## v0.14.0-rc.1

- Die Instanzkarte bietet einen Umzug mit Daten oder das Kopieren der Einstellungen allein an. Für kompatible Compose-Projekte können Sie benannte Volumes zwischen zwei Servern übertragen.
- Fehlt restic, können Sie es im Umzugsformular oder unter „Sicherungen“ installieren. Die gewählten Server und Einstellungen bleiben während der Installation erhalten.
- Prüfen Sie vor dem Start Speicherbedarf, Versionsanforderungen, geschätzte Dauer sowie die separat zu prüfenden Adressen und Schlüssel. Die Übertragung erfolgt über geschützte Agentenverbindungen.
- Vor der Adressumschaltung prüft Arivo die Kopie und den App-Start. Der parallele Betrieb beider Instanzen erfordert eine Bestätigung. Das Löschen der Quelle bleibt ein eigener Schritt.
- API und MCP erfordern Zugriff auf beide Server und eine gesonderte Startfreigabe durch den Inhaber.

## v0.13.0-rc.1

- Unter „Alle Server“ gibt es jetzt Einrichtungsprofile. Vergleichen Sie den gewählten Knoten mit einem Profil, wählen Sie Änderungen aus oder speichern Sie eine lokale Ausnahme.
- Unter „Aufgaben“ können Sie eine Ereignisregel erstellen, im Testmodus prüfen und ihre Häufigkeit begrenzen. Auslöser sind unter anderem Dienststatus, Datenträgerbelegung und neue Updates.
- Der Wartungsplan zeigt die Serverreihenfolge, Prüfungen von Speicherplatz und Sicherungen, gewählte Updates und mögliche Ausfallzeiten. Bei Problemen pausiert die Ausführung. Ein Neustart erfordert eine gesonderte Entscheidung.
- Profile, Regeln und Pläne haben eigene API- und MCP-Berechtigungen. Vor der Ausführung prüft Arivo die Rechte des Erstellers erneut, einschließlich des Zugriffs über Gruppen.
- Die Vorlagenprüfung berücksichtigt die Reihenfolge der Katalogversionen. Eine erneut veröffentlichte ältere Version verdeckt keinen neueren Katalog mehr.

## v0.12.1-rc.1

- Unter Einstellungen → Zugriff → Benutzer und Rollen können Sie Arivo-Gruppen erstellen, Kollegen einladen und Rechte ändern. Die Prüfung der wirksamen Rechte zeigt, welche Zuweisung die gewählte Aktion erlaubt.
- Beim Rechteentzug verlieren bisherige Sitzungen und offene Freigabeanfragen ihre Gültigkeit. Vor dem Löschen zeigt das Panel die Betroffenen an. Der Hauptinhaber ist geschützt.
- Unter „Benutzer und SSH“ gibt es auf dem gewählten Server einen Bereich für lokale Linux-Benutzer und -Gruppen. Sie können Einträge erstellen und Mitgliedschaften ändern. Beim Löschen bleiben Home-Verzeichnisse und Dateien erhalten.
- Systemkonten und außerhalb des Panels angelegte Benutzer sind schreibgeschützt. Die Verwaltung über API und MCP erfordert eigene Linux-Rechte, eine Prüfung des Plans und eine Entscheidung des Inhabers.

## v0.12.0-rc.1

- Öffnen Sie „Karte“ in der Serververwaltung oder „Verbindungen“ bei einem bestimmten Dienst. Die Karte zeigt abhängige Komponenten, Ports, Domains, Abhängigkeiten und Volumes. Manuell erstellte Verbindungen sind gesondert gekennzeichnet.
- Prüfen Sie vor dem Stoppen einer Instanz oder eines Dienstes, welche Komponenten davon abhängen. Auf dem Smartphone stehen dieselben Informationen als Liste zur Verfügung.
- „Benutzer und SSH“ zeigt Systemkonten, Sitzungen, den verfügbaren Verlauf und Schlüsselfingerabdrücke. Auf einem vorbereiteten Server können Sie befristeten Zugriff gewähren und entziehen. Nach Ablauf der Frist lehnt OpenSSH neue Anmeldungen mit diesem Schlüssel auch dann ab, wenn das Panel offline ist. Bestehende Sitzungen bleiben aktiv.
- Für Karte und SSH gibt es eigene Berechtigungsbereiche in API und MCP. Der Inhaber muss die Vergabe und den Entzug befristeter Zugriffe bestätigen.

## v0.11.2-rc.1

- Wählen Sie auf der Abhängigkeitsseite des Git-Projekts bis zu acht Pakete und prüfen Sie die Änderungen vor dem Anlegen eines Branches. Unterstützt werden genaue Versionen in requirements.txt und direkte npm-Abhängigkeiten mit kompatibler package-lock.json.
- Zum Schreiben ist ein separates, kurzlebiges Token erforderlich. Der Bereitstellungsschlüssel behält seine Rechte. Das Anlegen eines Branches erfordert die Zustimmung des Inhabers und löst keine Bereitstellung in Arivo aus.
- Vom Ergebnis aus können Sie einen PR oder MR anlegen und den vorbereiteten Commit für das Update prüfen. Prüfung und Start der App sind getrennte Schritte.
- API und MCP nutzen getrennte Vorgänge für die Vorbereitung eines Branches und die Installation eines fertigen Builds. Schreibzugangsdaten werden weder in der Warteschlange noch im Protokoll gespeichert.
- Vor dem Update prüft das Panel, ob die Agenten die ausgewählte Vorabversion beziehen können. Bei inkompatiblen Knoten sehen Sie, ob Sie den Kanal wechseln oder den Agenten über das Installationsprogramm aktualisieren müssen.
- Mitglieder und API-Schlüssel erhalten die Ergebnisse von Instanzvorgängen ohne Startbefehle, Variablen oder gespeicherte Verbindungen.

## v0.11.1-rc.1

- Bereitstellungsassistent und Instanzkarte prüfen Git, SSH-Client und Docker-Komponenten. Prüfen Sie den Plan und installieren Sie fehlende Pakete aus einer vertrauenswürdigen Quelle, ohne das Formular zu schließen.
- In den erweiterten Datenträgereinstellungen können Sie jetzt smartmontools installieren und die SMART-Prüfung wiederholen. Wenn der Server keine Messwerte liefert, erklärt das Panel die Einschränkung.
- Unter „Build-Abhängigkeiten“ können Sie einen vorbereiteten Commit oder ein Image wählen. Vor dem Start sehen Sie die bisherige und die neue Version. Ändert sich die Quelle nach der Prüfung, ist eine erneute Prüfung nötig.
- Bei einem aktualisierten Projekt wird das Image an das geprüfte Manifest gebunden. Ein veralteter Abhängigkeitsbericht wird nicht auf den neuen Build übertragen.

## v0.11.0-rc.1

- Unter Wartung → Updates → Panel und Agenten können Sie Vorabversionen wählen. Karte, Warnung und Warteschlange kennzeichnen diese Versionen. Ein Kanalwechsel und die tägliche Prüfung installieren keine Pakete.
- Das Installationsprogramm behält den ursprünglichen Kanal bei. Bei Updates werden Quelle, Signatur, Plattform und genaue Version geprüft. Die Installation einer Vorabversion erfordert eine gesonderte Zustimmung. Ältere Versionen werden nicht angeboten.
- Der Kanal ist über API und MCP verfügbar. Schlüssel mit reinem Lesezugriff können weder den Kanal ändern noch Updates installieren.
- Unter „Systempakete“ sehen Sie den Downloadfortschritt aus den Repositorys und die Prüfergebnisse. Das Panel meldet nicht erreichbare Quellen und einen belegten Paketmanager.
- Die Abfrage der Ubuntu-Sicherheitshinweise wurde korrigiert. Gestoppte Instanzen werden getrennt von fehlgeschlagenen Prüfungen angezeigt.
- Das Zugriffsprotokoll zeigt Quelle, Ziel und den bekannten Grund einer Ablehnung. Auf Wunsch erkennt Arivo Namen von Bots und Programmen anhand des User-Agent.
- Im Bereitstellungsassistenten können Sie einen SSH-Schlüssel für ein einzelnes Repository erstellen und den Zugriff prüfen. Für mehrere private Projekte gibt es eine GitHub.com-Verbindung mit Repository-Auswahl.
- Auf dem Desktop öffnen sich Benachrichtigungen neben der Glocke. Die Liste kürzt lange IDs. Durch Anklicken sehen Sie die Details.

## v0.10.0-rc.1

- Die systemd-Dienstkarte trennt aktuellen Zustand und Autostart. Sie zeigt die letzte Beendigung, Timer, Ports und Abhängigkeiten. Für zugelassene Dienste können Sie Autostart und Grenzwerte nach einer Vorschau ändern.
- „Datenträger und Bereinigung“ zeigt die Belegung von Partitionen und Inodes, Docker-Volumes, App-Dateien und Protokollen samt Verlauf und zeitgesteuerter Prognose. Sie können einzelne Objekte auswählen und die Bereinigung bestätigen.
- Der erweiterte Modus zeigt bei vorhandenem Zugriff SMART-Werte und ermöglicht das schreibgeschützte Einhängen vorbereiteter ext4-Partitionen des Administrators. Für die neuen Vorgänge gibt es eigene API- und MCP-Rechte.
- Die Katalogprüfung wiederholt Leseversuche bei vorübergehenden Netzwerkfehlern und zeigt, an welcher Stelle der Download abbrach. Signaturprüfung und gesonderte Bestätigung vor der Übernahme bleiben bestehen.

## v0.9.0-rc.1

- Der neue Filter „Sicherheit“ im Update-Center unterscheidet Herstellerkorrekturen, Befunde aus CI-Berichten, Supportfristen und Fälle mit unzureichenden Angaben.
- Auf der Instanzkarte können Sie Abhängigkeiten anhand von Lockdateien prüfen und eine SBOM für den gewählten Build hochladen. Offene PRs und MRs sind über die eingerichtete Git-Verbindung zugänglich.
- Bei einer kurzen Störung der Registry wiederholt Arivo den Download des Docker-Images innerhalb der ursprünglichen Zeitgrenze. Das Panel erklärt Fehler bei Zugriff, Tag, Zertifikat und Downloadlimit getrennt.
- Das Ereignisprotokoll bietet Filter, Änderungen an Einstellungen und einen Einstieg über einen gewählten Zeitpunkt im Diagramm.
- Unter Übersicht → Verfügbarkeit können Sie HTTP, TLS, DNS und TCP von einem anderen verbundenen Server aus prüfen lassen. Ausfälle des Beobachters sind gesondert gekennzeichnet.
- Die Diagnose auf der App-Karte zeigt den Zustand von Prozess, Port, Route und Ressourcen. Hintergrunddienste benötigen keine Website-Prüfung.

## v0.8.0-rc.1

- Unter Dienste → Komponenten können Sie ein Systempaket aus der Liste zugelassener Pakete installieren. Der Plan zeigt Versionen, Abhängigkeiten, Quelle und Speicherbedarf.
- Wartung → Updates umfasst APT- und DNF-Updates, Sicherheitskorrekturen und Wartungsfenster. Ein Neustart erfordert eine eigene Entscheidung. Sobald der Server wieder erreichbar ist, können Sie den geladenen Kernel prüfen.
- Apps werden einzeln in der festgelegten Reihenfolge aktualisiert. Jede Installation wird geprüft. Ein Fehler pausiert die Warteschlange. Beim Fortsetzen werden abgeschlossene Schritte übersprungen.
- Für Schlüssel und Mitglieder gibt es jetzt eigene Berechtigungsbereiche für Systempakete, Neustarts und Gruppenupdates.

## v0.7.0-rc.1

- Unter Projekte → Vorlagen können Sie einen signierten Katalog prüfen und übernehmen. Dafür müssen Sie weder das Panel aktualisieren noch installierte Apps neu starten.
- Vor der Katalogveröffentlichung werden Änderungen an Images und zugehörigen Diensten geprüft. Sie können eine signierte Datei manuell hochladen oder eine geplante Aufgabe verwenden.
- Unter „Wartung“ finden Sie geschützte App-Sicherungen und Testwiederherstellungen. Die Instanzkarte zeigt das Datum der Sicherung und der erfolgreichen Prüfung.
- Vor dem Update einer App aus einer Vorlage zeigt Arivo Änderungen an und prüft Einstellungen, Ressourcen und Datensicherung.

## v0.6.0-rc.1

- Unter Dienste → Komponenten sehen Sie Angaben zu Betriebssystempaketen, Docker-Werkzeugen, Diensten und Apps. Der letzte Stand bleibt auch ohne Serververbindung abrufbar.
- Wartung → Updates zeigt die Komponentenversionen mehrerer Server zusammen. Zeitgesteuerte Prüfungen und Benachrichtigungen werden unabhängig von der Installation eingerichtet.
- Unter Wartung → Aufgaben können Sie eine Zeitzone wählen, Zeitpläne vorab prüfen und frühere Ausführungen ansehen. Einfache Zeitpläne und cron nutzen dieselbe Zeitsteuerung.
- Unter Protokoll → Anfragen können Sie HTTP-Ereignisse des Panels, von Caddy und Traefik erfassen. Die Erfassung ist standardmäßig aus. Das Speichern vollständiger IP-Adressen erfordert eine eigene Einstellung.

## v0.5.0-rc.1

- Unter „Einstellungen“ können Sie Benutzer einladen, Zugriffe auf Server, Projekte oder einzelne Instanzen begrenzen und aktive Sitzungen widerrufen. Das Hauptkonto des Inhabers bleibt erhalten.
- Unter „Integrationen“ können Sie API-Schlüssel mit ausgewählten Bereichen, Vorgängen und Freigabeanforderungen ausstellen. Die OpenAPI-Beschreibung und die MCP-Werkzeuge nutzen dieselben Berechtigungsprüfungen.
- Die Glocke in der Kopfzeile zeigt Benachrichtigungen und Pläne, die auf eine Entscheidung warten. Das Lesen einer Nachricht erteilt keine Freigabe.
- Die Navigation ist in acht Bereiche gegliedert. Domains finden Sie unter „Netzwerk“, Updates unter „Wartung“ und den Zustellverlauf unter „Protokoll“. Bisherige Links bleiben gültig.

## v0.4.0-rc.1

- Wählen Sie unter Projekte → Bereitstellen ein Image, Compose, ein Linux-Programm, Git oder eine Vorlage. Bei Dateien auf einem VPS sehen Sie Server, Stammordner und Zielpfad. Eine Compose-Datei mit fertigen Images können Sie einfügen oder vom Gerät hochladen.
- Fügen Sie für ein privates Repository im Assistenten ein Token oder einen SSH-Schlüssel hinzu. Gewähren Sie einmaligen Zugriff oder speichern Sie ihn für das Projekt. Für die Wiederverwendung auf dem Server wählen Sie Integrationen → Git und Registrys.
- Private Registrys verwenden eigene Zugangsdaten. Prüfen Sie vor der Bereitstellung Image-Manifest, Architektur und Version. Die Prüfung lädt keine Schichten herunter.
- Aktualisieren Sie den Agenten auf dem entfernten Server auf diese Version, um die neuen Funktionen zu nutzen. Installieren Sie die Vorabversion über den Link dieser Ausgabe. Der stabile Kanal bleibt unverändert.

## v0.3.3

- Start, Stopp, Neustart und Rückkehr zur vorherigen Version zeigen den Fortschritt und aktualisieren den Status ohne F5. Schließt der Proxy beim Portwechsel die Verbindung, prüft das Panel das Ergebnis anhand der Aufgabennummer. Sie müssen den Befehl nicht erneut senden.
- Unter „Projekte“ oder auf der Karte des verwalteten Dienstes können Sie eine einzelne Arivo-Instanz entfernen, auch prod oder die letzte Instanz eines Projekts. Sie entscheiden dabei, ob dauerhafte Daten erhalten bleiben oder gelöscht werden. Zum Entfernen einer Instanz auf einem anderen Server benötigt dessen Agent mindestens Version 0.3.3.
- Mit „Trennen“ neben der App-Adresse geben Sie den Namen für die Liste freier Domains zurück. Hat sich die Zuweisung geändert, fordert Arivo eine erneute Prüfung an. DNS bleibt beim Anbieter.
- Beim Entfernen der letzten Git-Instanz deaktiviert Arivo den Projekt-Webhook und leert dessen Warteschlange. Eine neue App mit demselben Namen erhält keine alten Aufgaben.

## v0.3.2

- Beim Wechsel zwischen Caddy und Traefik über die Panel-Domain verbindet sich der Tab erneut und zeigt das Ergebnis ohne F5. Prüfen Sie die Adressen und bestätigen Sie den Wechsel innerhalb von 150 Sekunden. Ohne Bestätigung stellt der Server den alten Modus wieder her.
- Traefik lädt vorbereitete Zertifikate direkt beim Start. Beim Proxywechsel erscheint das interne Zertifikat nicht mehr vorübergehend. Einzelne Dienste mit TLS-Durchleitung per SNI verwenden weiterhin ihre eigenen Zertifikate.
- Wählen Sie unter „Dienste“ CPU, Arbeitsspeicher, Lesen oder Schreiben, um die am stärksten beanspruchten Dienste und Container zu sehen. Ein zweiter Klick kehrt die Sortierung um, ein dritter stellt die ursprüngliche Reihenfolge wieder her. Die Liste wird mit den Messwerten aktualisiert.
- Vor der Wiederherstellung erstellt Arivo eine Notfallsicherung und prüft, ob Panel-Dienst und Container gestoppt sind. Lässt sich der Stopp nicht bestätigen, bleiben die Dateien an ihrem Platz. Der Update-Status zeigt die Fehlerursache.
- Das Panel unterscheidet Updateversuche auch bei abweichenden Serveruhren anhand der Vorgangsnummer. Es bleibt mit Agenten der Version 0.3.1 kompatibel.
- Erneutes Anmelden und Navigieren im Browserverlauf öffnen keine namensgleiche Instanz auf einem anderen Server mehr. Bei der Rückkehr zum Tab aktualisiert Arivo den Bereitstellungsstatus und setzt die Überwachung fort. Die Hintergrundaktualisierung wartet, bis der Dialog geschlossen ist.
- Nach mehr als 35 Sekunden ohne neue Messwerte warnt das Panel vor veralteten Daten. Die durchschnittliche Übertragungsrate berücksichtigt die Beobachtungszeit. Der Bericht zeigt, welcher Teil des Zeitraums erfasst wurde.

## v0.3.1

- Unter Projekte → Vorlagen stehen jetzt 22 Apps bereit. Prüfen Sie vor dem Start die Serverkompatibilität, bereiten Sie Passwörter vor und sehen Sie, welche Ports geöffnet werden. Für die Installation auf einem anderen Server aktualisieren Sie dessen Agenten auf 0.3.1.
- Für Docker und den Hauptdienst von Compose können Sie bis zu 16 direkte TCP- und UDP-Bindungen anlegen. Standardmäßig sind sie nur auf dem Server selbst verfügbar. Aktivieren Sie die Veröffentlichung per IP gesondert.
- Für den Telegram-Proxy gibt es einen Link und einen QR-Code. Der Zugriff auf Outline Manager lässt sich über SSH einrichten. Für 3x-ui können Sie einen internen TCP-Port wählen und TLS über Traefik anhand des SNI-Namens durchleiten.
- Beim Serverwechsel blendet das Panel die Aktionen des vorherigen Knotens sofort aus. Der Bestätigungsdialog zeigt, auf welchem Server der Befehl ausgeführt wird.
- Nach einem Update prüft das Panel den Dienststatus vor der ersten Projektanzeige. Nach einem Schreibfehler gleicht Arivo Instanzen mit den Serverdaten ab. Bei der Rückkehr zur vorherigen App-Version bleiben aktuelle Domains und Portfreigaben erhalten.
- Angenommene Git-Webhooks werden bis zum Start der Bereitstellung gespeichert. Eine wiederholte Zustellung desselben Ereignisses erzeugt nur eine Aufgabe. Bei einer Gruppenbereitstellung verwenden alle Server denselben Commit.
- Korrigiert wurden fehlende Meldungen bei langen Warteschlangen, die Wiederherstellung des Messwertverlaufs und die Anzeige langer Bereitstellungen.
- Nach einem Dienstneustart wartet Arivo bis zu drei Sekunden, wenn eine Hintergrundaktualisierung das Speichern oder Entfernen einer Route blockiert. Compose-Tag-Konflikte und die Build-Bereinigung wurden korrigiert. Die Proxy-Einstellungen zeigen Unterschiede zur Version für Neuinstallationen.

## v0.3.0

- Wählen Sie bei der Installation oder unter Netzwerk → Proxy zwischen Caddy, Traefik und dem Betrieb ohne Proxy. Jeder Server speichert die Auswahl separat. Bestehende Installationen behalten ihren Modus.
- Ohne Proxy sind Apps über localhost auf dem Server erreichbar. Der direkte IP-Zugriff wird separat aktiviert. Das Panel bleibt über einen SSH-Tunnel erreichbar. Optional können Sie unverschlüsseltes HTTP für eine IP-Adresse zulassen.
- Caddy und Traefik fordern Website-Zertifikate automatisch an. Beim Wechsel bewahrt Arivo gültige Zertifikate und prüft die Erreichbarkeit der Routen.
- Mit Traefik können Websites und einzelne TCP-Dienste Port 443 gemeinsam nutzen. Geben Sie für die TLS-Durchleitung ohne Entschlüsselung einen eigenen SNI-Namen an.
- Der Tab „Ports“ zeigt, welche App Verbindungen annimmt und welche UFW-Regeln gelten. Änderungen erfordern eine Vorschau und Bestätigung. Ohne Bestätigung stellt der Server die vorherigen Einstellungen wieder her.
- Sie können Domains ausgewählten Diensten und externen Containern mit Verwaltungsfreigabe zuweisen. Beim Entzug der Freigabe werden die Routen deaktiviert.
- Feldhilfen erscheinen beim Überfahren mit der Maus, bei Tastaturfokus und bei Berührung. Warnungen vor Zugriffsänderungen bleiben sichtbar.
- Jeder Tab nutzt einen eigenen Cookie-Pfad. Übliche Anfragen an die API einer App auf einem benachbarten Port übertragen das Panel-Cookie nicht mehr.

## v0.2.1

- Auf einem VPS mit aktivem UFW zeigt das Installationsprogramm die benötigten HTTPS-Ports und fragt gesondert um Erlaubnis. Schlägt die Zertifikatsausstellung fehl, können Sie die Installation wiederholen, ohne das Panel zu entfernen.
- Beim Verbinden von Domains und Veröffentlichen von Apps können Sie fehlende Ports in UFW freigeben. Das Panel prüft die Antwort der Domain und ermöglicht eine erneute HTTPS-Einrichtung.
- War die Anmeldung über die öffentliche IP-Adresse bereits aktiviert, bleibt sie auch nach der Bestätigung einer Domain möglich. Unter „Einstellungen → Adressen“ können Sie die IP-Anmeldung unabhängig von den Domains deaktivieren.
- Hinter einem verwalteten Caddy zeigt das Ereignisprotokoll die Clientadresse. Arivo prüft die Herkunft von Anfragen am lokalen Port.
- Unter Einstellungen → Zugriff können Sie das Passwort ändern, den zweiten Faktor ein- oder ausschalten und Passkeys verwalten. Änderungen erfordern die Bestätigung des Inhabers.
- Bei der ersten Anmeldung erklärt das Panel, wie Sie über SSH einen gültigen Code erhalten. Die Anleitung für den Tunnel berücksichtigt einen abweichenden SSH-Port.
- Einstellungen, Projekte, Meldungen und Protokolle haben jetzt eine Bereichsnavigation. Laden Sie Protokolle von Server, Panel, Diensten, Containern und dem letzten Docker-Build herunter. Docker-Fehler zeigen die Ursache, auch bei verschachteltem OverlayFS.
- Unter „Updates“ sind abgeschlossene Aufgaben älterer Versionen ausgeblendet. Bei künftigen Updates lädt die Oberfläche automatisch neu oder warnt bei einem geöffneten Formular.

## v0.2.0

- Unter „Server“ und in Telegram gibt es jetzt eine Übersicht der gesamten Infrastruktur. Im Bot können Sie einen Server auswählen, um Diagramme, Projekte und Ereignisse anzuzeigen.
- Für Diagramme stehen eine Stunde, sechs Stunden, ein Tag und eine Woche zur Verfügung. Standard sind sechs Stunden.
- Beim Anlegen eines Projekts können Sie einen oder mehrere Server auswählen und das Ergebnis auf jedem Server verfolgen.
- Sie können eine Instanz mit Einstellungen und Variablen umziehen. Bereiten Sie Daten aus Volumes und Datenbanken getrennt vor. Bestätigen Sie den Stopp auf dem Quellserver erst nach der Prüfung des neuen Starts.

## v0.1.7

- Nach dem Leeren des Chats öffnen Sie mit /start das Telegram-Menü erneut. Der Bot entfernt den Befehl und das alte Menü erst nach Bestätigung der neuen Antwort.
- In Telegram können Sie die Serverkarte und Diagramme für CPU, Arbeitsspeicher, Datenträger und Datenverkehr aktivieren. Discord bietet eine Karte beim Verbindungstest und ein Diagramm im Tagesbericht.
- Nachrichten heben Messwerte, Fehlerursachen und Quellenangaben hervor. E-Mails enthalten einen Betreff und eine HTML-Alternative. Im Zustellprotokoll finden Sie den vollständigen Text.
- Telegram, Discord, E-Mail und Webhooks haben eigene Warteschlangen. Arivo prüft Sendebestätigungen und berücksichtigt Anfragelimits. Bei einem erneuten Versuch erhält der Webhook denselben Zustellschlüssel.

## v0.1.6

- Unter „Domains“ finden Sie die Adressen von Panel und Apps sowie freie Namen. Fügen Sie 100 Domains als Liste hinzu, durchsuchen Sie diese und weisen Sie einer Instanz mehrere Adressen zu.
- Wählen Sie für eine Subdomain aus mehreren Zonen und legen Sie eine Standardzone fest. Das Panel und jede Instanz unterstützen bis zu 128 Namen.
- Nach der Antwort entfernt Telegram verarbeitete Befehle aus dem privaten Chat. Sie können das Löschen von Befehlen deaktivieren. Das Diagramm im Bericht wird gesondert aktiviert.

## v0.1.5

- Panel und Apps unterstützen bis zu 16 Domains. Wählen Sie eine Hauptadresse und aktivieren Sie die Weiterleitung von den übrigen Namen.
- Nach der Bestätigung einer Domain bleibt die bereits aktivierte Anmeldung über eine private IP und localhost erhalten.
- Bei lokalen .test-Domains verwendet die HTTPS-Prüfung das Caddy-Zertifikat des Servers. Protokoll und Benachrichtigungen zeigen Adresse und Fehlerursache.
- In Telegram gibt es jetzt ein Menü mit Schaltflächen. Der Bot aktualisiert eine einzelne Nachricht, antwortet schneller auf Befehle und sendet Fehler mit Erklärungen separat.
- Die Schaltfläche „Dienst öffnen“ ist in der Projekttabelle jetzt ausgerichtet.
- Diagramme stellen nach dem Wiederverbinden den Verlauf wieder her und zeigen Messlücken.

## v0.1.4

- Im Installationsprogramm wählen Sie zwischen nativem Betrieb und Docker. In beiden Modi laufen die Apps auf dem Server.
- Für externe Dienste können Sie Start, Stopp und Update getrennt erlauben. Bei Compose können Sie einen einzelnen Dienst oder gesondert das gesamte Projekt aktualisieren.
- Vergleichen Sie vor dem Start den installierten Git-Commit oder das Docker-Image mit der verfügbaren Version.
- Änderungen an Port und Domain lassen sich ohne neuen Build speichern. Bei einem Konflikt zeigt das Panel den belegten Port und schlägt einen freien vor.
- Beim Neuladen der Seite erscheint die Verbindungswarnung erst nach einem fehlgeschlagenen Verbindungsversuch.
- Die Update-Seite zeigt die Änderungen der Version und die gewählten Server. Die Installation erfordert eine gesonderte Bestätigung.
- Auswahllisten übernehmen das Farbschema des Panels und lassen sich per Tastatur bedienen.

## v0.1.3

- Sie können den HTTP-Port einer laufenden App ohne Neustart veröffentlichen. Die Instanzliste zeigt eine Adresse für den Browser.
- Wenn sich die IP-Adressen der Container ändern, stellt das Panel die Routen für Website und API wieder her.
- Sie können einzelne Variablen ändern oder löschen. Die übrigen Werte bleiben erhalten.
- Neu sind manuelle Updates aus Git und die automatische Bereitstellung nur für ausgewählte Instanzen.

## v0.1.2

- Die automatische Compose-Erkennung schlägt Hauptdienst, Ports, erforderliche Variablen und API-Pfade vor.
- Unter „Einstellungen“ können Sie HTTPS für eine private IP aktivieren und das Vertrauenszertifikat herunterladen.
- Ein veraltetes Anmeldeformular fordert Sie vor dem Senden eines Einmalcodes auf, die Seite neu zu laden.

## v0.1.1

- Neu sind ein einfacher Bereitstellungsmodus, Meldungen zum Aufgabenabschluss, das Systemjournal und Angaben zu Anmeldeversuchen.
- Unter „Dienste“ sehen Sie die aktuelle Auslastung auch bei ausgeschalteter Verlaufsaufzeichnung.
- Der Inhaber kann ein Passwort, ein Passwort mit Zwei-Faktor-Authentifizierung oder einen Passkey wählen.
- Beim Entfernen des Panels können bereitgestellte Apps erhalten bleiben.

## v0.1.0

- Die erste Version des Linux-Panels bietet Überwachung, Projekte, Domains, Benachrichtigungen und Serververbindungen.
- Das Installationsprogramm prüft die Signaturen der Versionen für x86_64 und ARM64.
