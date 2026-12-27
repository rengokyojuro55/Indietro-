// Motore Rust (engine/src/lib.rs). Tutte le chiamate sono bloccanti: usarle da una coda in background.
#ifndef INDIETRO_ENGINE_H
#define INDIETRO_ENGINE_H

#include <stdint.h>

// Esito delle chiamate.
#define IN_OK 0
#define IN_FAILED 1
#define IN_NOT_SENT 2 // sessione assente o caduta, nessun tocco inviato: si puo' riconnettere e riprovare

typedef void (*in_log_callback)(const char *line);

void in_set_log(in_log_callback callback);
void in_free(char *ptr);

// `services`: una riga per annuncio Bonjour, "porta\tidentifier\tauthTag". `*error` va liberato con in_free.
int32_t in_connect(const char *pairing_path, const char *host, const char *services, uint16_t *used_port, char **error);
void in_disconnect(void);
int32_t in_status(char **version, uint8_t *developer_mode, uint8_t *hid_available, char **error);
int32_t in_mount_ddi(const char *image, const char *manifest, const char *trust_cache, char **error);

// kind: 0 = swipe dal bordo sinistro, 1 = tocco sul pulsante in alto, 2 = trascina giu'.
// x, y sono frazioni dello schermo (0-1). Il flusso resta aperto per idle_seconds dopo l'ultimo gesto.
int32_t in_back(uint8_t kind, float x, float y, uint32_t idle_seconds, char **error);

#endif
